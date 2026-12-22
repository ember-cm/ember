use ember_protocol::Change;
use std::collections::HashSet;
use std::fs;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
use std::path::{Component, Path, PathBuf};

use ember_model::{Error, Node, Value};
use ember_protocol::Data;
use serde::{Deserialize, Serialize};

use crate::args::{fields, secret, text};
use crate::copy::replace_with;
use crate::fetch::{Checksum, checksum, connection, download, expected, refuse, url};
use crate::file::{Found, Meta, Overlay, Wanted, follow, look};
use crate::http::{Client, https, no_roots_hint};
use crate::{Outcome, map};

pub const NAME: &str = "unarchive";
const SHOWN_CHANGES: usize = 20;
const ARGUMENTS: &[&str] = &[
    "src",
    "dest",
    "remote_src",
    "creates",
    "strip_components",
    "owner",
    "group",
    "checksum",
    "timeout",
    "ca_path",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    Url {
        url: String,
        secret: bool,
        checksum: Option<Checksum>,
        timeout: u64,
        ca_path: Option<String>,
    },
    Host(String),
    Controller(String),
    Cached {
        sha256: String,
        name: String,
    },
}

const KEEP_CACHED: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

fn cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?;
    Some(base.join("ember/files"))
}

enum Opened {
    Ready(Archive),
    Skip(String),
    Upload,
}

fn cached(sha256: &str, name: &str) -> Result<Opened, String> {
    let dir = cache_dir().ok_or("the agent has no HOME for its cache")?;
    let path = dir.join(sha256);
    let mut file = match fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Opened::Upload),
        Err(error) => return Err(format!("cannot read `{}`: {error}", path.display())),
    };
    if crate::copy::hash_file(&path)? != sha256 {
        let _ = fs::remove_file(&path);
        return Ok(Opened::Upload);
    }
    let _ = file.set_modified(std::time::SystemTime::now());
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let old = entry
                .metadata()
                .ok()
                .and_then(|meta| meta.modified().ok())
                .and_then(|time| time.elapsed().ok())
                .is_some_and(|age| age > KEEP_CACHED);
            if old {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
    Ok(Opened::Ready(Archive {
        file,
        shown: format!("`{name}`"),
        _download: None,
    }))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub source: Source,
    pub dest: String,
    pub creates: Option<String>,
    pub strip: usize,
    pub owner: Option<String>,
    pub group: Option<String>,
}

fn absolute(node: &Node, key: &str) -> Result<String, Error> {
    let path = text(node, key)?;
    if path.starts_with('/') {
        Ok(path)
    } else {
        Err(Error::new(
            node.origin.clone(),
            format!("`{key}` must be absolute, not `{path}`"),
        ))
    }
}

pub fn from_node(node: &Node) -> Result<Args, Error> {
    refuse(
        NAME,
        node,
        &[
            (
                "mode",
                "the modes from the archive are kept; change them with a `file` task afterwards",
            ),
            (
                "extra_opts",
                "Ember unpacks archives itself; use `strip_components: 1` for --strip-components=1",
            ),
            (
                "validate_certs",
                "certificates are always checked; trust another CA with `ca_path`",
            ),
            (
                "copy",
                "use `remote_src: true` for an archive that is already on the host",
            ),
            ("list_files", "the result does not list files yet"),
            (
                "include",
                "unpacking parts of an archive is not supported yet",
            ),
            (
                "exclude",
                "unpacking parts of an archive is not supported yet",
            ),
        ],
    )?;
    let entries = fields(NAME, node, ARGUMENTS)?;
    let src_node = entries
        .get("src")
        .ok_or_else(|| Error::new(node.origin.clone(), "`unarchive` needs `src`"))?;
    let dest_node = entries
        .get("dest")
        .ok_or_else(|| Error::new(node.origin.clone(), "`unarchive` needs `dest`"))?;
    let dest = absolute(dest_node, "dest")?;
    let remote = match entries.get("remote_src") {
        None => false,
        Some(Node {
            value: Value::Bool(flag),
            ..
        }) => *flag,
        Some(other) => {
            return Err(Error::new(
                other.origin.clone(),
                "`remote_src` must be true or false",
            ));
        }
    };
    let src = text(src_node, "src")?;
    let checksum_node = entries.get("checksum");
    let source = if src.contains("://") {
        let address = url(src_node, "src")?;
        let checksum = checksum_node.map(checksum).transpose()?;
        if !https(&address) && checksum.is_none() {
            return Err(Error::new(
                src_node.origin.clone(),
                "a plain http download needs `checksum`",
            )
            .hint("use https, or add `checksum: sha256:<hex>`"));
        }
        let (timeout, ca_path) = connection(entries)?;
        Source::Url {
            url: address,
            secret: secret(src_node),
            checksum,
            timeout,
            ca_path,
        }
    } else {
        for key in ["checksum", "timeout", "ca_path"] {
            if let Some(value) = entries.get(key) {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("`{key}` only applies when `src` is a URL"),
                ));
            }
        }
        if remote {
            Source::Host(absolute(src_node, "src")?)
        } else {
            if src.is_empty() || src.ends_with('/') {
                return Err(Error::new(
                    src_node.origin.clone(),
                    "`src` must name an archive",
                ));
            }
            Source::Controller(src)
        }
    };
    let creates = entries
        .get("creates")
        .map(|node| absolute(node, "creates"))
        .transpose()?;
    let strip = match entries.get("strip_components") {
        None => 0,
        Some(node) => match node.value {
            Value::Int(count) if (0..=16).contains(&count) => usize::try_from(count).unwrap_or(0),
            _ => {
                return Err(Error::new(
                    node.origin.clone(),
                    "`strip_components` must be a whole number from 0 to 16",
                ));
            }
        },
    };
    let text_of = |key: &str| entries.get(key).map(|node| text(node, key)).transpose();
    Ok(Args {
        source,
        dest,
        creates,
        strip,
        owner: text_of("owner")?,
        group: text_of("group")?,
    })
}

enum Kind {
    Directory,
    File(u64),
    Link(PathBuf),
}

struct Planned {
    index: usize,
    path: PathBuf,
    kind: Kind,
    mode: u32,
    replace: bool,
}

pub(crate) struct Archive {
    file: fs::File,
    shown: String,
    _download: Option<Download>,
}

pub(crate) struct Download(pub(crate) PathBuf);

impl Drop for Download {
    fn drop(&mut self) {
        if self.0.is_dir() {
            let _ = fs::remove_dir_all(&self.0);
        } else {
            let _ = fs::remove_file(&self.0);
        }
    }
}

impl Archive {
    fn reader(&mut self) -> Result<tar::Archive<Box<dyn Read + '_>>, String> {
        self.file
            .seek(SeekFrom::Start(0))
            .map_err(|error| format!("cannot read {}: {error}", self.shown))?;
        let mut magic = [0u8; 2];
        let read = self
            .file
            .read(&mut magic)
            .map_err(|error| format!("cannot read {}: {error}", self.shown))?;
        self.file
            .seek(SeekFrom::Start(0))
            .map_err(|error| format!("cannot read {}: {error}", self.shown))?;
        let reader: Box<dyn Read + '_> = if read == 2 && magic == [0x1f, 0x8b] {
            Box::new(flate2::read::GzDecoder::new(BufReader::new(&mut self.file)))
        } else {
            Box::new(BufReader::new(&mut self.file))
        };
        Ok(tar::Archive::new(reader))
    }
}

fn open(args: &Args, view: Option<&Overlay>) -> Result<Opened, String> {
    match &args.source {
        Source::Cached { sha256, name } => cached(sha256, name),
        Source::Host(path) => {
            let file = match fs::File::open(path) {
                Ok(file) => file,
                Err(_) if !matches!(follow(Path::new(path), view)?, Found::Missing) => {
                    return Ok(Opened::Skip(format!(
                        "`{path}` would be written by an earlier task"
                    )));
                }
                Err(error) => return Err(format!("cannot read `{path}`: {error}")),
            };
            Ok(Opened::Ready(Archive {
                file,
                shown: format!("`{path}`"),
                _download: None,
            }))
        }
        Source::Controller(path) => Err(format!(
            "`{path}` is on the controller; unpacking controller files is not supported yet"
        )),
        Source::Url {
            url: address,
            secret,
            checksum,
            timeout,
            ca_path,
        } => {
            let shown = if *secret {
                "the secret URL".to_owned()
            } else {
                address.clone()
            };
            let hint = |error: String| no_roots_hint(&error, ca_path.as_deref());
            let client = Client::new(*timeout, ca_path.as_deref(), https(address)).map_err(hint)?;
            let wanted = expected(checksum.as_ref(), address, || {
                Client::new(*timeout, ca_path.as_deref(), true)
            })
            .map_err(hint)?;
            let path = std::env::temp_dir().join(format!(
                ".ember-unarchive-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let removed = Download(path.clone());
            let mut file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(|error| format!("cannot create `{}`: {error}", path.display()))?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
                .map_err(|error| format!("cannot protect `{}`: {error}", path.display()))?;
            let (hex, _) = download(&client, address, &shown, &mut file).map_err(hint)?;
            if let Some(wanted) = wanted {
                if wanted != hex {
                    return Err(format!(
                        "the download of {shown} has sha256 {hex}, but `checksum` expects {wanted}"
                    ));
                }
            }
            Ok(Opened::Ready(Archive {
                file,
                shown,
                _download: Some(removed),
            }))
        }
    }
}

static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn relative(path: &Path, strip: usize, shown: &str) -> Result<Option<PathBuf>, String> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts.push(part),
            Component::CurDir => {}
            _ => {
                return Err(format!(
                    "{shown} contains the unsafe path `{}`",
                    path.display()
                ));
            }
        }
    }
    if parts.len() <= strip {
        return Ok(None);
    }
    Ok(Some(parts.iter().skip(strip).collect()))
}

fn inside(entry: &Path, target: &Path) -> bool {
    if target.is_absolute() {
        return false;
    }
    let mut depth: isize = entry.components().count() as isize - 1;
    for component in target.components() {
        match component {
            Component::ParentDir => depth -= 1,
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            _ => return false,
        }
        if depth < 0 {
            return false;
        }
    }
    true
}

fn same_file(entry: &mut impl Read, path: &Path, size: u64) -> io::Result<bool> {
    let mut file = fs::File::open(path)?;
    if file.metadata()?.len() != size {
        return Ok(false);
    }
    let mut left = vec![0u8; 64 * 1024];
    let mut right = vec![0u8; 64 * 1024];
    loop {
        let read = entry.read(&mut left)?;
        if read == 0 {
            return Ok(true);
        }
        let chunk = right.get_mut(..read).unwrap_or_default();
        file.read_exact(chunk)?;
        if left.get(..read) != Some(&*chunk) {
            return Ok(false);
        }
    }
}

pub fn run(args: &Args, overlay: Option<&mut Overlay>) -> Result<Outcome, String> {
    let view = overlay.as_deref();
    if let Some(creates) = &args.creates {
        if !matches!(look(Path::new(creates), view)?, Found::Missing) {
            return Ok(Outcome::skipped(format!("`{creates}` exists")));
        }
    }
    let dest = PathBuf::from(&args.dest);
    match follow(&dest, view)? {
        Found::Directory(_) => {}
        Found::Missing => {
            return Err(format!(
                "`{}` does not exist; create it with a `file` task first",
                args.dest
            ));
        }
        other => {
            return Err(format!(
                "`{}` is {}, not a directory",
                args.dest,
                other.name()
            ));
        }
    }
    let mut archive = match open(args, view)? {
        Opened::Ready(archive) => archive,
        Opened::Skip(reason) => return Ok(Outcome::skipped(reason)),
        Opened::Upload => {
            return Ok(Outcome {
                changed: false,
                failed: false,
                skipped: None,
                changes: Vec::new(),
                data: map(vec![("need_upload", Data::Bool(true))]),
            });
        }
    };
    let wanted = Wanted::from_parts(args.owner.as_deref(), args.group.as_deref(), None)?;
    let ids = wanted.over(Meta {
        uid: None,
        gid: None,
        mode: None,
    });
    let virtual_dest = view.is_some_and(|overlay| overlay.recorded(&dest));
    let mut planned = Vec::new();
    let mut total = 0usize;
    let mut seen = HashSet::new();
    {
        let mut reader = archive.reader()?;
        let shown = archive_name(&args.source);
        let list = reader
            .entries()
            .map_err(|error| format!("cannot read {shown}: {error}"))?;
        for (index, entry) in list.enumerate() {
            let mut entry = entry.map_err(|error| format!("cannot read {shown}: {error}"))?;
            let raw = entry
                .path()
                .map_err(|error| format!("cannot read {shown}: {error}"))?
                .into_owned();
            let Some(path) = relative(&raw, args.strip, &shown)? else {
                continue;
            };
            let header = entry.header();
            let mode = header.mode().unwrap_or(0o644) & 0o7777;
            let kind = match header.entry_type() {
                tar::EntryType::Directory => Kind::Directory,
                tar::EntryType::Regular | tar::EntryType::Continuous => Kind::File(entry.size()),
                tar::EntryType::Symlink => {
                    let target = entry
                        .link_name()
                        .map_err(|error| format!("cannot read {shown}: {error}"))?
                        .map(std::borrow::Cow::into_owned)
                        .unwrap_or_default();
                    if !inside(&path, &target) {
                        return Err(format!(
                            "{shown} has a link `{}` that points outside `dest`",
                            path.display()
                        ));
                    }
                    Kind::Link(target)
                }
                tar::EntryType::XGlobalHeader | tar::EntryType::XHeader => continue,
                tar::EntryType::Link => {
                    return Err(format!(
                        "{shown} has a hard link `{}`; hard links are not supported yet",
                        path.display()
                    ));
                }
                _ => {
                    return Err(format!(
                        "{shown} has the special file `{}`, which is refused",
                        path.display()
                    ));
                }
            };
            total += 1;
            if !seen.insert(path.clone()) {
                return Err(format!("{shown} has `{}` more than once", path.display()));
            }
            let full = dest.join(&path);
            let differs = if virtual_dest || view.is_some_and(|overlay| overlay.recorded(&full)) {
                true
            } else {
                let current = fs::symlink_metadata(&full).ok();
                let owned = |meta: &fs::Metadata| {
                    ids.uid.is_none_or(|uid| uid == meta.uid())
                        && ids.gid.is_none_or(|gid| gid == meta.gid())
                };
                match (&kind, current) {
                    (_, None) => true,
                    (Kind::Directory, Some(meta)) => {
                        !meta.is_dir() || meta.mode() & 0o7777 != mode || !owned(&meta)
                    }
                    (Kind::File(size), Some(meta)) => {
                        !meta.is_file()
                            || meta.mode() & 0o7777 != mode
                            || !owned(&meta)
                            || !same_file(&mut entry, &full, *size).map_err(|error| {
                                format!("cannot read `{}`: {error}", full.display())
                            })?
                    }
                    (Kind::Link(target), Some(meta)) => {
                        !meta.file_type().is_symlink()
                            || fs::read_link(&full).ok().as_ref() != Some(target)
                            || !owned(&meta)
                    }
                }
            };
            if differs {
                let replace = fs::symlink_metadata(&full).is_ok();
                planned.push(Planned {
                    index,
                    path,
                    kind,
                    mode,
                    replace,
                });
            }
        }
    }
    let shown = archive_name(&args.source);
    let mut changes = Vec::new();
    if !planned.is_empty() {
        changes.push(Change::add(format!(
            "unpack {} of {total} entries from {shown} into {}",
            planned.len(),
            args.dest
        )));
        for item in planned.iter().take(SHOWN_CHANGES) {
            let what = match (&item.kind, item.replace) {
                (Kind::Directory, false) => "create the directory",
                (Kind::Directory, true) => "update the directory",
                (Kind::File(_), false) => "create",
                (Kind::File(_), true) => "update",
                (Kind::Link(_), false) => "create the link",
                (Kind::Link(_), true) => "update the link",
            };
            let text = format!("  {what} {}", item.path.display());
            changes.push(if item.replace {
                Change::update(text)
            } else {
                Change::add(text)
            });
        }
        if planned.len() > SHOWN_CHANGES {
            changes.push(Change::update(format!(
                "  … and {} more",
                planned.len() - SHOWN_CHANGES
            )));
        }
    }
    match overlay {
        Some(overlay) => {
            for item in &planned {
                let meta = Meta {
                    uid: ids.uid,
                    gid: ids.gid,
                    mode: Some(item.mode),
                };
                let found = match &item.kind {
                    Kind::Directory => Found::Directory(meta),
                    Kind::File(_) => Found::File(meta),
                    Kind::Link(target) => Found::Link(target.clone(), meta),
                };
                overlay.record(&dest.join(&item.path), found, !item.replace);
            }
        }
        None if !planned.is_empty() => write(&mut archive, args, &dest, &planned, ids)?,
        None => {}
    }
    Ok(Outcome {
        changed: !planned.is_empty(),
        failed: false,
        skipped: None,
        changes,
        data: map(vec![
            ("dest", Data::Str(args.dest.clone())),
            ("src", Data::Str(shown)),
            (
                "entries",
                Data::Int(i64::try_from(total).unwrap_or(i64::MAX)),
            ),
            (
                "unpacked",
                Data::Int(i64::try_from(planned.len()).unwrap_or(i64::MAX)),
            ),
        ]),
    })
}

fn archive_name(source: &Source) -> String {
    match source {
        Source::Url { secret: true, .. } => "the secret URL".to_owned(),
        Source::Url { url, .. } => url.clone(),
        Source::Host(path) | Source::Controller(path) | Source::Cached { name: path, .. } => {
            format!("`{path}`")
        }
    }
}

fn through_links(dest: &Path, path: &Path) -> Result<(), String> {
    let mut current = dest.to_owned();
    let parents: Vec<_> = path
        .parent()
        .map(|p| p.components().collect())
        .unwrap_or_default();
    for part in parents {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(format!(
                    "`{}` is a link; unpacking through it is refused",
                    current.display()
                ));
            }
            Ok(meta) if !meta.is_dir() => {
                return Err(format!("`{}` is not a directory", current.display()));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&current)
                    .map_err(|error| format!("cannot create `{}`: {error}", current.display()))?;
            }
            Err(error) => return Err(format!("cannot read `{}`: {error}", current.display())),
        }
    }
    Ok(())
}

fn write(
    archive: &mut Archive,
    args: &Args,
    dest: &Path,
    planned: &[Planned],
    ids: Meta,
) -> Result<(), String> {
    let shown = archive_name(&args.source);
    let wanted: std::collections::HashMap<usize, &Planned> =
        planned.iter().map(|item| (item.index, item)).collect();
    let mut directories = Vec::new();
    let mut reader = archive.reader()?;
    let list = reader
        .entries()
        .map_err(|error| format!("cannot read {shown}: {error}"))?;
    for (index, entry) in list.enumerate() {
        let Some(item) = wanted.get(&index) else {
            continue;
        };
        let mut entry = entry.map_err(|error| format!("cannot read {shown}: {error}"))?;
        let full = dest.join(&item.path);
        through_links(dest, &item.path)?;
        let failed =
            |what: &str, error: io::Error| format!("cannot {what} `{}`: {error}", full.display());
        let existing = fs::symlink_metadata(&full).ok();
        match &item.kind {
            Kind::Directory => {
                match existing {
                    Some(meta) if meta.is_dir() => {}
                    Some(_) => {
                        return Err(format!(
                            "`{}` exists and is not a directory, but the archive has a directory there",
                            full.display()
                        ));
                    }
                    None => fs::create_dir(&full).map_err(|error| failed("create", error))?,
                }
                directories.push((full, item.mode));
            }
            Kind::File(_) => {
                if existing.as_ref().is_some_and(fs::Metadata::is_dir) {
                    return Err(format!(
                        "`{}` is a directory, but the archive has a file there",
                        full.display()
                    ));
                }
                let target = Meta {
                    uid: ids.uid,
                    gid: ids.gid,
                    mode: Some(item.mode),
                };
                replace_with(&full, target, None, |file| {
                    io::copy(&mut entry, file)
                        .map(|_| true)
                        .map_err(|error| format!("cannot unpack `{}`: {error}", full.display()))
                })?;
            }
            Kind::Link(target) => {
                if existing.as_ref().is_some_and(fs::Metadata::is_dir) {
                    return Err(format!(
                        "`{}` is a directory, but the archive has a link there",
                        full.display()
                    ));
                }
                let name = full
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let temporary =
                    full.with_file_name(format!(".{name}.ember-{}", std::process::id()));
                let _ = fs::remove_file(&temporary);
                std::os::unix::fs::symlink(target, &temporary)
                    .map_err(|error| failed("link", error))?;
                if ids.uid.is_some() || ids.gid.is_some() {
                    std::os::unix::fs::lchown(&temporary, ids.uid, ids.gid)
                        .map_err(|error| failed("change the owner of", error))?;
                }
                fs::rename(&temporary, &full).map_err(|error| {
                    let _ = fs::remove_file(&temporary);
                    failed("replace", error)
                })?;
            }
        }
    }
    for (path, mode) in directories.into_iter().rev() {
        if ids.uid.is_some() || ids.gid.is_some() {
            chown(&path, ids.uid, ids.gid).map_err(|error| {
                format!("cannot change the owner of `{}`: {error}", path.display())
            })?;
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(mode))
            .map_err(|error| format!("cannot change the mode of `{}`: {error}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use ember_protocol::Data;

    use super::{Args, Source, from_node, run};
    use crate::file::Overlay;

    enum Item<'a> {
        Dir(&'a str, u32),
        File(&'a str, &'a str, u32),
        Link(&'a str, &'a str),
    }

    fn header(name: &str, kind: tar::EntryType, mode: u32, size: u64) -> tar::Header {
        let mut header = tar::Header::new_gnu();
        let bytes = name.as_bytes();
        let field = &mut header.as_old_mut().name;
        field.fill(0);
        field[..bytes.len()].copy_from_slice(bytes);
        header.set_entry_type(kind);
        header.set_mode(mode);
        header.set_size(size);
        header.set_uid(1234);
        header.set_gid(1234);
        header.set_cksum();
        header
    }

    fn archive(path: &Path, items: &[Item<'_>]) {
        let file = std::fs::File::create(path).unwrap();
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        for item in items {
            match item {
                Item::Dir(name, mode) => {
                    let header = header(name, tar::EntryType::Directory, *mode, 0);
                    builder.append(&header, std::io::empty()).unwrap();
                }
                Item::File(name, content, mode) => {
                    let header = header(name, tar::EntryType::Regular, *mode, content.len() as u64);
                    builder.append(&header, content.as_bytes()).unwrap();
                }
                Item::Link(name, target) => {
                    let mut header = header(name, tar::EntryType::Symlink, 0o777, 0);
                    let field = &mut header.as_old_mut().linkname;
                    field[..target.len()].copy_from_slice(target.as_bytes());
                    header.set_cksum();
                    builder.append(&header, std::io::empty()).unwrap();
                }
            }
        }
        builder
            .into_inner()
            .unwrap()
            .finish()
            .unwrap()
            .flush()
            .unwrap();
    }

    fn args(src: &Path, dest: &Path) -> Args {
        Args {
            source: Source::Host(src.display().to_string()),
            dest: dest.display().to_string(),
            creates: None,
            strip: 1,
            owner: None,
            group: None,
        }
    }

    fn field(data: &Data, key: &str) -> i64 {
        match data {
            Data::Map(fields) => match fields.iter().find(|(name, _)| name == key) {
                Some((_, Data::Int(value))) => *value,
                _ => panic!("no {key}"),
            },
            _ => panic!("not a map"),
        }
    }

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o7777
    }

    const RELEASE: &[Item<'static>] = &[
        Item::Dir("tool-1.0/", 0o755),
        Item::File("tool-1.0/tool", "#!/bin/sh\n", 0o755),
        Item::Dir("tool-1.0/share/", 0o750),
        Item::File("tool-1.0/share/README", "read me\n", 0o644),
        Item::Link("tool-1.0/share/latest", "README"),
    ];

    #[test]
    fn unpacks_only_what_differs() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("tool.tar.gz");
        let dest = dir.path().join("opt");
        std::fs::create_dir(&dest).unwrap();
        archive(&src, RELEASE);
        let mut overlay = Overlay::default();
        let checked = run(&args(&src, &dest), Some(&mut overlay)).unwrap();
        assert!(checked.changed);
        assert!(overlay.recorded(&dest.join("share/README")));
        assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0);
        let first = run(&args(&src, &dest), None).unwrap();
        assert_eq!(
            first.changes.first().map(|change| change.text.as_str()),
            Some(
                format!(
                    "unpack 4 of 4 entries from `{}` into {}",
                    src.display(),
                    dest.display()
                )
                .as_str()
            )
        );
        assert_eq!(
            std::fs::read_to_string(dest.join("tool")).unwrap(),
            "#!/bin/sh\n"
        );
        assert_eq!(mode(&dest.join("tool")), 0o755);
        assert_eq!(mode(&dest.join("share")), 0o750);
        assert_eq!(
            std::fs::read_link(dest.join("share/latest")).unwrap(),
            Path::new("README")
        );
        let again = run(&args(&src, &dest), None).unwrap();
        assert!(!again.changed, "{:?}", again.changes);
        std::fs::write(dest.join("share/README"), "changed\n").unwrap();
        std::fs::set_permissions(dest.join("tool"), std::fs::Permissions::from_mode(0o700))
            .unwrap();
        let fixed = run(&args(&src, &dest), None).unwrap();
        assert_eq!(field(&fixed.data, "unpacked"), 2);
        assert_eq!(field(&fixed.data, "entries"), 4);
        assert_eq!(
            std::fs::read_to_string(dest.join("share/README")).unwrap(),
            "read me\n"
        );
        assert_eq!(mode(&dest.join("tool")), 0o755);
        let mut created = args(&src, &dest);
        created.creates = Some(dest.join("tool").display().to_string());
        assert_eq!(
            run(&created, None).unwrap().skipped.as_deref(),
            Some(format!("`{}` exists", dest.join("tool").display()).as_str())
        );
    }

    #[test]
    fn refuses_entries_that_leave_dest() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("opt");
        std::fs::create_dir(&dest).unwrap();
        let cases: &[(&[Item<'_>], &str)] = &[
            (
                &[Item::File("x/../../evil", "x", 0o644)],
                "contains the unsafe path `x/../../evil`",
            ),
            (
                &[Item::Link("x/abs", "/etc/passwd")],
                "has a link `abs` that points outside `dest`",
            ),
            (
                &[Item::Link("x/up", "../../etc")],
                "has a link `up` that points outside `dest`",
            ),
        ];
        for (index, (items, message)) in cases.iter().enumerate() {
            let src = dir.path().join(format!("{index}.tar.gz"));
            archive(&src, items);
            let error = run(&args(&src, &dest), None).unwrap_err();
            assert!(error.contains(message), "{error}");
        }
        std::os::unix::fs::symlink("/tmp", dest.join("share")).unwrap();
        let src = dir.path().join("through.tar.gz");
        archive(&src, &[Item::File("x/share/file", "x", 0o644)]);
        let error = run(&args(&src, &dest), None).unwrap_err();
        assert!(
            error.ends_with("is a link; unpacking through it is refused"),
            "{error}"
        );
        let missing = args(&src, &dir.path().join("none"));
        assert!(
            run(&missing, None)
                .unwrap_err()
                .contains("does not exist; create it with a `file` task first")
        );
    }

    #[test]
    fn downloads_archives_from_urls() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("tool.tar.gz");
        archive(&src, RELEASE);
        let bytes: &'static [u8] = Box::leak(std::fs::read(&src).unwrap().into_boxed_slice());
        let server = crate::fetch::tests::serve(vec![("/tool.tar.gz", 200, bytes, None)], false);
        let dest = dir.path().join("opt");
        std::fs::create_dir(&dest).unwrap();
        let digest = crate::copy::digest(bytes);
        let mut wanted = args(&src, &dest);
        wanted.source = Source::Url {
            url: format!("{}/tool.tar.gz", server.base),
            secret: false,
            checksum: Some(crate::fetch::Checksum::Sha256(digest)),
            timeout: 5,
            ca_path: None,
        };
        assert!(run(&wanted, None).unwrap().changed);
        assert!(!run(&wanted, None).unwrap().changed);
        assert_eq!(server.hits("/tool.tar.gz"), 2);
        assert_eq!(
            std::fs::read_to_string(dest.join("share/README")).unwrap(),
            "read me\n"
        );
    }

    #[test]
    fn reads_arguments() {
        let parse = |yaml: &str| {
            let node = ember_yaml::load(yaml, "t.yml").unwrap();
            from_node(&node).map_err(|error| error.to_string())
        };
        let local = parse("src: release.tar.gz\ndest: /srv\n").unwrap();
        assert_eq!(
            local.source,
            Source::Controller("release.tar.gz".to_owned())
        );
        let remote =
            parse("src: /tmp/a.tgz\ndest: /srv\nremote_src: true\nstrip_components: 1\n").unwrap();
        assert_eq!(remote.source, Source::Host("/tmp/a.tgz".to_owned()));
        assert_eq!(remote.strip, 1);
        for (yaml, message) in [
            (
                "src: /a\ndest: /srv\nmode: '0755'\n",
                "the modes from the archive are kept",
            ),
            (
                "src: /a\ndest: /srv\nextra_opts: [--strip-components=1]\n",
                "use `strip_components: 1`",
            ),
            (
                "src: http://example.com/a.tgz\ndest: /srv\n",
                "a plain http download needs `checksum`",
            ),
            ("src: /a\ndest: srv\n", "`dest` must be absolute, not `srv`"),
            (
                "src: a.tgz\ndest: /srv\nremote_src: true\n",
                "`src` must be absolute, not `a.tgz`",
            ),
            (
                "src: /a\ndest: /srv\nchecksum: sha256:abc\n",
                "`checksum` only applies when `src` is a URL",
            ),
        ] {
            let error = parse(yaml).unwrap_err();
            assert!(error.contains(message), "{yaml}: {error}");
        }
    }
}
