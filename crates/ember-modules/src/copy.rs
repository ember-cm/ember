use ember_protocol::{Change, Text};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, chown};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ember_model::{Error, Node, Value};
use ember_protocol::Data;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::args::{fields, secret, text};
use crate::file::{Found, Meta, Overlay, Wanted, attributes, follow, look, parent_exists};
use crate::{Outcome, Stop, map};

pub const NAME: &str = "copy";
pub const TEMPLATE: &str = "template";
pub const INLINE: usize = 32 * 1024;
pub const LARGEST: usize = 900 * 1024;
const BEFORE: u64 = 256 * 1024;
const NEW_MODE: u32 = 0o644;
pub const COPY_ARGUMENTS: &[&str] = &[
    "dest", "src", "content", "mode", "owner", "group", "force", "validate",
];
pub const TEMPLATE_ARGUMENTS: &[&str] =
    &["dest", "src", "mode", "owner", "group", "force", "validate"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Content { text: String, secret: bool },
    File(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    pub source: Source,
    pub dest: String,
    pub mode: Option<u32>,
    pub owner: Option<String>,
    pub group: Option<String>,
    pub force: bool,
    pub validate: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub dest: String,
    pub content: Option<Vec<u8>>,
    pub sha256: String,
    pub size: u64,
    pub mode: Option<u32>,
    pub owner: Option<String>,
    pub group: Option<String>,
    pub force: bool,
    pub validate: Option<Vec<String>>,
    pub diff: bool,
}

impl Spec {
    pub fn args(&self, content: &[u8], diff: bool) -> Args {
        Args {
            dest: self.dest.clone(),
            content: (content.len() <= INLINE).then(|| content.to_vec()),
            sha256: digest(content),
            size: u64::try_from(content.len()).unwrap_or(u64::MAX),
            mode: self.mode,
            owner: self.owner.clone(),
            group: self.group.clone(),
            force: self.force,
            validate: self.validate.clone(),
            diff,
        }
    }
}

pub fn digest(content: &[u8]) -> String {
    Sha256::digest(content)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn spec(module: &str, node: &Node) -> Result<Spec, Error> {
    let allowed = if module == TEMPLATE {
        TEMPLATE_ARGUMENTS
    } else {
        COPY_ARGUMENTS
    };
    if let Value::Map(entries) = &node.value {
        for (key, hint) in [
            ("path", "name the file to write with `dest`"),
            (
                "remote_src",
                "copying files that are already on the host is not supported yet",
            ),
            ("backup", "backups are not supported yet"),
        ] {
            if let Some(value) = entries.get(key) {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("`{module}` has no argument `{key}`"),
                )
                .hint(hint));
            }
        }
    }
    let entries = fields(module, node, allowed)?;
    let dest_node = entries
        .get("dest")
        .ok_or_else(|| Error::new(node.origin.clone(), format!("`{module}` needs `dest`")))?;
    let dest = text(dest_node, "dest")?;
    if !dest.starts_with('/') {
        return Err(Error::new(
            dest_node.origin.clone(),
            format!("`dest` must be absolute, not `{dest}`"),
        ));
    }
    if dest.ends_with('/') {
        return Err(Error::new(
            dest_node.origin.clone(),
            "`dest` must name the file, not a directory",
        ));
    }
    let source = match (entries.get("src"), entries.get("content")) {
        (Some(src), None) => {
            let path = text(src, "src")?;
            if path.is_empty() || path.ends_with('/') {
                return Err(Error::new(
                    src.origin.clone(),
                    "`src` must name a file; copying directories is not supported yet",
                ));
            }
            Source::File(path)
        }
        (None, Some(content)) => Source::Content {
            text: match &content.value {
                Value::Str(text) => text.clone(),
                _ => {
                    return Err(Error::new(content.origin.clone(), "`content` must be text")
                        .hint("render structured data with a filter, such as `{{ data | to_nice_json }}`"));
                }
            },
            secret: secret(content),
        },
        (Some(_), Some(content)) => {
            return Err(Error::new(
                content.origin.clone(),
                "`copy` takes either `src` or `content`, not both",
            ));
        }
        (None, None) => {
            let wanted = if module == TEMPLATE {
                "`src`"
            } else {
                "`src` or `content`"
            };
            return Err(Error::new(
                node.origin.clone(),
                format!("`{module}` needs {wanted}"),
            ));
        }
    };
    let attributes = ownership(entries, &dest, dest_node, node)?;
    let force = match entries.get("force") {
        None => true,
        Some(Node {
            value: Value::Bool(flag),
            ..
        }) => *flag,
        Some(other) => {
            return Err(Error::new(
                other.origin.clone(),
                "`force` must be true or false",
            ));
        }
    };
    let validate = match entries.get("validate") {
        None => None,
        Some(command) => {
            let line = text(command, "validate")?;
            let words = shlex::split(&line)
                .filter(|words| !words.is_empty())
                .ok_or_else(|| {
                    Error::new(
                        command.origin.clone(),
                        "`validate` is not a valid command line",
                    )
                })?;
            if !words.iter().any(|word| word.contains("%s")) {
                return Err(Error::new(
                    command.origin.clone(),
                    "`validate` must contain %s, which becomes the path of the new file",
                ));
            }
            Some(words)
        }
    };
    Ok(Spec {
        source,
        dest,
        mode: attributes.mode,
        owner: attributes.owner,
        group: attributes.group,
        force,
        validate,
    })
}

pub(crate) fn ownership(
    entries: &ember_model::Map,
    dest: &str,
    dest_node: &Node,
    node: &Node,
) -> Result<crate::file::Args, Error> {
    let as_file = Node {
        value: Value::Map(
            entries
                .iter()
                .filter(|(key, _)| matches!(key.as_str(), "mode" | "owner" | "group"))
                .map(|(key, value)| (key.clone(), value.clone()))
                .chain(std::iter::once((
                    "path".to_owned(),
                    Node {
                        value: Value::Str(dest.to_owned()),
                        tag: None,
                        origin: dest_node.origin.clone(),
                    },
                )))
                .collect(),
        ),
        tag: None,
        origin: node.origin.clone(),
    };
    crate::file::from_node(&as_file)
}

pub(crate) fn run(args: &Args, overlay: Option<&mut Overlay>) -> Result<Outcome, Stop> {
    let path = PathBuf::from(&args.dest);
    let shown = path.display();
    let wanted = Wanted::from_parts(args.owner.as_deref(), args.group.as_deref(), args.mode)?;
    let view = overlay.as_deref();
    let virtual_file = view.is_some_and(|overlay| overlay.recorded(&path));
    let meta = match look(&path, view)? {
        Found::Missing => {
            parent_exists(&path, view)?;
            None
        }
        Found::File(meta) => Some(meta),
        Found::Directory(_) => {
            return Err(format!("`{shown}` is a directory; `dest` must name the file").into());
        }
        Found::Link(..) => {
            return Err(match follow(&path, view)? {
                Found::File(_) => {
                    format!("`{shown}` is a link; set `dest` to the file it points to")
                }
                other => format!("`{shown}` is a link to {}", other.name()),
            }
            .into());
        }
        Found::Other(_) => return Err(format!("`{shown}` is a special file").into()),
    };
    let same = match &meta {
        Some(_) if virtual_file => false,
        Some(_) => hash_file(&path)? == args.sha256,
        None => false,
    };
    let write = !same && (meta.is_none() || args.force);
    let mut lead = Vec::new();
    let mut actions = Vec::new();
    if write {
        lead.push(match meta {
            None => (
                Some(path.clone()),
                Change::add(
                    "create",
                    Text::new()
                        .path(&shown)
                        .detail(format!("{} bytes", args.size)),
                ),
            ),
            Some(_) => (
                None,
                Change::update(
                    "replace",
                    Text::new()
                        .plain("the content of ")
                        .path(&shown)
                        .detail(format!("{} bytes", args.size)),
                ),
            ),
        });
    }
    let current = meta.unwrap_or_else(Meta::created);
    attributes(&wanted, &path, Some(current), false, &mut actions);
    let changes = crate::file::summarize(lead, &actions);
    let mut data = vec![
        ("dest", Data::Str(args.dest.clone())),
        ("checksum", Data::Str(args.sha256.clone())),
        (
            "size",
            Data::Int(i64::try_from(args.size).unwrap_or(i64::MAX)),
        ),
    ];
    if write {
        data.push(("created", Data::Bool(meta.is_none())));
    }
    if write
        && args.diff
        && meta.is_some()
        && !virtual_file
        && let Some(before) = before(&path)
    {
        data.push(("before", Data::Str(before)));
    }
    match overlay {
        Some(overlay) => {
            if write || !actions.is_empty() {
                overlay.record(&path, Found::File(wanted.over(current)), false);
            }
        }
        None if write => {
            let Some(content) = &args.content else {
                return Ok(Outcome {
                    changed: false,
                    failed: false,
                    skipped: None,
                    changes: Vec::new(),
                    data: map(vec![("need_content", Data::Bool(true))]),
                });
            };
            if digest(content) != args.sha256 {
                return Err("the content does not match its checksum".to_owned().into());
            }
            let fallback = Meta {
                mode: Some(NEW_MODE),
                ..Meta::created()
            };
            let target = wanted.over(meta.unwrap_or(fallback));
            replace(&path, content, target, args.validate.as_deref())?;
        }
        None => {
            for action in &actions {
                action.apply()?;
            }
        }
    }
    Ok(Outcome {
        changed: !changes.is_empty(),
        failed: false,
        skipped: None,
        changes,
        data: map(data),
    })
}

pub(crate) fn hash_file(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(buffer.get(..read).unwrap_or_default());
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn before(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    if metadata.len() > BEFORE {
        return None;
    }
    String::from_utf8(fs::read(path).ok()?).ok()
}

pub(crate) fn replace(
    path: &Path,
    content: &[u8],
    target: Meta,
    validate: Option<&[String]>,
) -> Result<(), String> {
    replace_with(path, target, validate, |file| {
        file.write_all(content)
            .map(|()| true)
            .map_err(|error| format!("cannot write next to `{}`: {error}", path.display()))
    })
    .map(|_| ())
}

pub(crate) fn replace_with(
    path: &Path,
    target: Meta,
    validate: Option<&[String]>,
    fill: impl FnOnce(&mut fs::File) -> Result<bool, String>,
) -> Result<bool, String> {
    let failed =
        |what: &str, error: std::io::Error| format!("cannot {what} `{}`: {error}", path.display());
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temporary = path.with_file_name(format!(".{name}.ember-{}", std::process::id()));
    let _ = fs::remove_file(&temporary);
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(|error| failed("write next to", error))?;
        if !fill(&mut file)? {
            return Ok(false);
        }
        file.sync_all()
            .map_err(|error| failed("write next to", error))?;
        let own = fs::metadata(&temporary).map_err(|error| failed("write next to", error))?;
        let uid = target.uid.filter(|uid| *uid != own.uid());
        let gid = target.gid.filter(|gid| *gid != own.gid());
        if uid.is_some() || gid.is_some() {
            chown(&temporary, uid, gid).map_err(|error| failed("change the owner of", error))?;
        }
        if let Some(mode) = target.mode {
            fs::set_permissions(&temporary, fs::Permissions::from_mode(mode))
                .map_err(|error| failed("change the mode of", error))?;
        }
        if let Some(command) = validate {
            check(command, &temporary)?;
        }
        match fs::rename(&temporary, path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::ResourceBusy => {
                in_place(&temporary, path, target).map_err(|error| failed("write", error))?;
                Ok(true)
            }
            Err(error) => Err(failed("replace", error)),
        }
    })();
    if !matches!(result, Ok(true)) {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn in_place(source: &Path, path: &Path, target: Meta) -> std::io::Result<()> {
    let content = fs::read(source)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)?;
    file.write_all(&content)?;
    file.sync_all()?;
    let own = file.metadata()?;
    let uid = target.uid.filter(|uid| *uid != own.uid());
    let gid = target.gid.filter(|gid| *gid != own.gid());
    if uid.is_some() || gid.is_some() {
        chown(path, uid, gid)?;
    }
    if let Some(mode) = target.mode {
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    fs::remove_file(source)
}

fn check(command: &[String], file: &Path) -> Result<(), String> {
    let shown = file.to_string_lossy();
    let argv: Vec<String> = command
        .iter()
        .map(|word| word.replace("%s", &shown))
        .collect();
    let (program, rest) = argv
        .split_first()
        .ok_or_else(|| "`validate` is empty".to_owned())?;
    let output = Command::new(program)
        .args(rest)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run `{program}` to validate: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let mut message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if message.is_empty() {
        message = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    }
    Err(format!("validation with `{program}` failed: {message}"))
}

#[cfg(test)]
mod tests {
    use super::{Args, Source, Spec, digest, run, spec};
    use crate::Stop;
    use crate::file::Overlay;
    use ember_protocol::Data;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    fn node(source: &str) -> ember_model::Node {
        ember_yaml::load(source, "tasks.yml").unwrap()
    }

    fn written(dest: &Path, content: &str) -> Args {
        let spec = Spec {
            source: Source::File("x".to_owned()),
            dest: dest.to_string_lossy().into_owned(),
            mode: None,
            owner: None,
            group: None,
            force: true,
            validate: None,
        };
        spec.args(content.as_bytes(), true)
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    fn field<'a>(data: &'a Data, key: &str) -> Option<&'a Data> {
        match data {
            Data::Map(entries) => entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    #[test]
    fn reads_arguments() {
        let parsed = spec(
            "copy",
            &node("{dest: /etc/motd, content: hi, mode: '0644', validate: 'check %s'}"),
        )
        .unwrap();
        assert_eq!(
            parsed.source,
            Source::Content {
                text: "hi".to_owned(),
                secret: false
            }
        );
        assert_eq!(parsed.mode, Some(0o644));
        assert_eq!(
            parsed.validate,
            Some(vec!["check".to_owned(), "%s".to_owned()])
        );
        assert!(parsed.force);
        let parsed = spec(
            "template",
            &node("{src: motd.j2, dest: /etc/motd, force: false}"),
        )
        .unwrap();
        assert_eq!(parsed.source, Source::File("motd.j2".to_owned()));
        assert!(!parsed.force);
        let error =
            |module: &str, source: &str| spec(module, &node(source)).unwrap_err().to_string();
        assert!(
            error("template", "{src: a, dest: /x, content: b}").contains("no argument `content`")
        );
        assert!(error("copy", "{src: a, dest: /x, content: b}").contains("not both"));
        assert!(error("copy", "{dest: /x}").contains("needs `src` or `content`"));
        assert!(error("copy", "{src: a, dest: x}").contains("must be absolute"));
        assert!(error("copy", "{src: a, dest: /etc/}").contains("must name the file"));
        assert!(error("copy", "{src: dir/, dest: /x}").contains("copying directories"));
        assert!(error("copy", "{src: a, path: /x}").contains("name the file to write with `dest`"));
        assert!(
            error("copy", "{src: a, dest: /x, remote_src: true}").contains("already on the host")
        );
        assert!(error("copy", "{content: {a: 1}, dest: /x}").contains("to_nice_json"));
        assert!(
            error("copy", "{content: a, dest: /x, validate: check}").contains("must contain %s")
        );
        assert!(error("copy", "{content: a, dest: /x, mode: 644}").contains("must be quoted"));
    }

    #[test]
    fn writes_once_and_keeps_the_old_mode() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("motd");
        let first = run(&written(&dest, "hello\n"), None).unwrap();
        assert!(first.changed);
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "hello\n");
        assert_eq!(mode(&dest), 0o644);
        assert!(!run(&written(&dest, "hello\n"), None).unwrap().changed);
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o600)).unwrap();
        let second = run(&written(&dest, "bye\n"), None).unwrap();
        assert!(second.changed);
        assert_eq!(
            field(&second.data, "before"),
            Some(&Data::Str("hello\n".to_owned()))
        );
        assert_eq!(mode(&dest), 0o600);
        let mut kept = written(&dest, "other\n");
        kept.force = false;
        assert!(!run(&kept, None).unwrap().changed);
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "bye\n");
        let leftovers = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(leftovers, 1);
    }

    #[test]
    fn a_failed_validation_leaves_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("config");
        std::fs::write(&dest, "good\n").unwrap();
        let mut args = written(&dest, "bad\n");
        args.validate = Some(vec![
            "grep".to_owned(),
            "-q".to_owned(),
            "good".to_owned(),
            "%s".to_owned(),
        ]);
        let error = run(&args, None).unwrap_err().to_string();
        assert!(error.contains("validation with `grep` failed"), "{error}");
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "good\n");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        let mut args = written(&dest, "still good\n");
        args.validate = Some(vec![
            "grep".to_owned(),
            "-q".to_owned(),
            "good".to_owned(),
            "%s".to_owned(),
        ]);
        assert!(run(&args, None).unwrap().changed);
    }

    #[test]
    fn large_files_are_sent_only_when_they_differ() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("big");
        let content = "x".repeat(super::INLINE + 1);
        let mut args = written(&dest, &content);
        assert!(args.content.is_none());
        let asked = run(&args, None).unwrap();
        assert_eq!(field(&asked.data, "need_content"), Some(&Data::Bool(true)));
        assert!(!dest.exists());
        args.content = Some(content.clone().into_bytes());
        assert!(run(&args, None).unwrap().changed);
        args.content = None;
        assert!(!run(&args, None).unwrap().changed);
        args.content = Some(b"tampered".to_vec());
        args.sha256 = digest(b"something else");
        assert!(
            run(&args, None)
                .unwrap_err()
                .to_string()
                .contains("does not match")
        );
    }

    #[test]
    fn check_mode_remembers_written_files() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("new");
        let mut overlay = Overlay::default();
        assert!(
            run(&written(&dest, "a"), Some(&mut overlay))
                .unwrap()
                .changed
        );
        assert!(!dest.exists());
        assert!(
            run(&written(&dest, "a"), Some(&mut overlay))
                .unwrap()
                .changed
        );
        let missing = dir.path().join("missing/new");
        let unknown = run(&written(&missing, "a"), Some(&mut overlay)).unwrap_err();
        assert!(
            matches!(&unknown, Stop::Unknown(_))
                && unknown.to_string().contains("does not exist yet"),
            "{unknown}"
        );
        let error = run(&written(&missing, "a"), None).unwrap_err().to_string();
        assert!(error.contains("create it first"), "{error}");
        std::os::unix::fs::symlink(&dest, dir.path().join("link")).unwrap();
        std::fs::write(&dest, "a").unwrap();
        let error = run(&written(&dir.path().join("link"), "a"), None)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("is a link; set `dest` to the file"),
            "{error}"
        );
    }
}
