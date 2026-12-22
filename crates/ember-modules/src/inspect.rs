use ember_protocol::Text;
use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use base64::Engine;
use ember_model::{Error, Node, Value};
use ember_protocol::Data;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::args::{fields, text};
use crate::file::{Accounts, Found, Meta, Overlay, follow, look};
use crate::{Outcome, map};

pub const STAT: &str = "stat";
pub const SLURP: &str = "slurp";
pub const FIND: &str = "find";
pub const SLURP_LARGEST: u64 = 256 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatArgs {
    pub path: String,
    pub follow: bool,
    pub checksum: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlurpArgs {
    pub src: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    File,
    Directory,
    Link,
    Any,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindArgs {
    pub paths: Vec<String>,
    pub patterns: Vec<String>,
    pub excludes: Vec<String>,
    pub kind: Kind,
    pub recurse: bool,
    pub hidden: bool,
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

fn flag(node: &Node, key: &str) -> Result<bool, Error> {
    match node.value {
        Value::Bool(flag) => Ok(flag),
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{key}` must be true or false"),
        )),
    }
}

fn list(node: &Node, key: &str) -> Result<Vec<String>, Error> {
    match &node.value {
        Value::List(items) => items.iter().map(|item| text(item, key)).collect(),
        _ => Ok(text(node, key)?
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect()),
    }
}

pub fn stat_args(node: &Node) -> Result<StatArgs, Error> {
    let entries = fields(
        STAT,
        node,
        &["path", "follow", "get_checksum", "checksum_algorithm"],
    )?;
    let path = entries
        .get("path")
        .ok_or_else(|| Error::new(node.origin.clone(), "`stat` needs `path`"))?;
    let mut args = StatArgs {
        path: absolute(path, "path")?,
        ..StatArgs::default()
    };
    if let Some(value) = entries.get("follow") {
        args.follow = flag(value, "follow")?;
    }
    if let Some(value) = entries.get("get_checksum") {
        args.checksum = flag(value, "get_checksum")?;
    }
    if let Some(value) = entries.get("checksum_algorithm") {
        if text(value, "checksum_algorithm")? != "sha256" {
            return Err(Error::new(
                value.origin.clone(),
                "`checksum_algorithm` can only be `sha256`",
            ));
        }
    }
    Ok(args)
}

pub fn slurp_args(node: &Node) -> Result<SlurpArgs, Error> {
    let entries = fields(SLURP, node, &["src", "path"])?;
    let src = entries
        .get("src")
        .or_else(|| entries.get("path"))
        .ok_or_else(|| Error::new(node.origin.clone(), "`slurp` needs `src`"))?;
    Ok(SlurpArgs {
        src: absolute(src, "src")?,
    })
}

pub fn find_args(node: &Node) -> Result<FindArgs, Error> {
    let entries = fields(
        FIND,
        node,
        &[
            "paths",
            "patterns",
            "excludes",
            "file_type",
            "recurse",
            "hidden",
        ],
    )?;
    let paths = entries
        .get("paths")
        .ok_or_else(|| Error::new(node.origin.clone(), "`find` needs `paths`"))?;
    let mut args = FindArgs {
        paths: list(paths, "paths")?,
        ..FindArgs::default()
    };
    if let Some(bad) = args.paths.iter().find(|path| !path.starts_with('/')) {
        return Err(Error::new(
            paths.origin.clone(),
            format!("`paths` must be absolute, not `{bad}`"),
        ));
    }
    if let Some(value) = entries.get("patterns") {
        args.patterns = list(value, "patterns")?;
    }
    if let Some(value) = entries.get("excludes") {
        args.excludes = list(value, "excludes")?;
    }
    if let Some(value) = entries.get("file_type") {
        args.kind = match text(value, "file_type")?.as_str() {
            "file" => Kind::File,
            "directory" => Kind::Directory,
            "link" => Kind::Link,
            "any" => Kind::Any,
            other => {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("`file_type` cannot be `{other}`"),
                )
                .hint("it is one of file, directory, link, any"));
            }
        };
    }
    if let Some(value) = entries.get("recurse") {
        args.recurse = flag(value, "recurse")?;
    }
    if let Some(value) = entries.get("hidden") {
        args.hidden = flag(value, "hidden")?;
    }
    Ok(args)
}

pub fn stat(args: &StatArgs, view: Option<&Overlay>) -> Result<Outcome, String> {
    let path = Path::new(&args.path);
    let found = if args.follow {
        follow(path, view)?
    } else {
        look(path, view)?
    };
    let accounts = Accounts::read();
    let mut fields = vec![
        ("exists", Data::Bool(!matches!(found, Found::Missing))),
        ("path", Data::Str(args.path.clone())),
    ];
    if !matches!(found, Found::Missing) {
        let real = if args.follow {
            fs::metadata(path).ok()
        } else {
            fs::symlink_metadata(path).ok()
        };
        let (meta, isdir, isreg, islnk) = match &found {
            Found::Directory(meta) => (*meta, true, false, false),
            Found::File(meta) => (*meta, false, true, false),
            Found::Link(_, meta) => (*meta, false, false, true),
            Found::Other(meta) => (*meta, false, false, false),
            Found::Missing => (
                Meta {
                    uid: None,
                    gid: None,
                    mode: None,
                },
                false,
                false,
                false,
            ),
        };
        let uid = meta.uid.unwrap_or(0);
        let gid = meta.gid.unwrap_or(0);
        fields.extend([
            ("isdir", Data::Bool(isdir)),
            ("isreg", Data::Bool(isreg)),
            ("islnk", Data::Bool(islnk)),
            ("mode", Data::Str(format!("{:04o}", meta.mode.unwrap_or(0)))),
            ("uid", Data::Int(i64::from(uid))),
            ("gid", Data::Int(i64::from(gid))),
            ("owner", Data::Str(accounts.user_name(uid))),
            ("group", Data::Str(accounts.group_name(gid))),
            (
                "size",
                Data::Int(
                    real.as_ref()
                        .map_or(0, |meta| i64::try_from(meta.len()).unwrap_or(i64::MAX)),
                ),
            ),
            ("mtime", Data::Float(real.as_ref().map_or(0.0, mtime))),
        ]);
        if let Found::Link(target, _) = &found {
            let source = fs::canonicalize(path)
                .unwrap_or_else(|_| path.parent().unwrap_or(path).join(target));
            fields.push(("lnk_target", Data::Str(target.display().to_string())));
            fields.push(("lnk_source", Data::Str(source.display().to_string())));
        }
        if args.checksum && real.as_ref().is_some_and(fs::Metadata::is_file) {
            let bytes =
                fs::read(path).map_err(|error| format!("cannot read `{}`: {error}", args.path))?;
            let digest: String = Sha256::digest(&bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            fields.push(("checksum", Data::Str(digest)));
        }
    }
    Ok(read_outcome(map(vec![("stat", map(fields))])))
}

pub fn slurp(args: &SlurpArgs, view: Option<&Overlay>) -> Result<Outcome, String> {
    let path = Path::new(&args.src);
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(_) if !matches!(follow(path, view)?, Found::Missing) => {
            return Ok(Outcome::unknown(
                Text::new()
                    .path(&args.src)
                    .plain(" would be written by an earlier task"),
            ));
        }
        Err(error) => return Err(format!("cannot read `{}`: {error}", args.src)),
    };
    if metadata.is_dir() {
        return Err(format!("`{}` is a directory", args.src));
    }
    if metadata.len() > SLURP_LARGEST {
        return Err(format!(
            "`{}` has {} bytes; `slurp` reads at most {SLURP_LARGEST}",
            args.src,
            metadata.len()
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(SLURP_LARGEST + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("cannot read `{}`: {error}", args.src))?;
    let content = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(read_outcome(map(vec![
        ("content", Data::Str(content)),
        ("encoding", Data::Str("base64".to_owned())),
        ("source", Data::Str(args.src.clone())),
    ])))
}

pub fn find(args: &FindArgs, view: Option<&Overlay>) -> Result<Outcome, String> {
    let mut found: Vec<(PathBuf, fs::Metadata)> = Vec::new();
    let mut examined = 0_i64;
    for root in &args.paths {
        let mut pending = vec![PathBuf::from(root)];
        while let Some(dir) = pending.pop() {
            let entries = match fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(error) if dir.as_os_str() == root.as_str() => {
                    if !matches!(follow(&dir, view)?, Found::Missing) {
                        return Ok(Outcome::unknown(
                            Text::new()
                                .path(root)
                                .plain(" would be created by an earlier task"),
                        ));
                    }
                    return Err(format!("cannot read `{root}`: {error}"));
                }
                Err(_) => continue,
            };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
                    continue;
                };
                examined += 1;
                if name.starts_with('.') && !args.hidden {
                    continue;
                }
                if args.recurse && metadata.is_dir() {
                    pending.push(entry.path());
                }
                let kind = metadata.file_type();
                let wanted = match args.kind {
                    Kind::File => kind.is_file(),
                    Kind::Directory => kind.is_dir(),
                    Kind::Link => kind.is_symlink(),
                    Kind::Any => true,
                };
                let matches = args.patterns.is_empty()
                    || args.patterns.iter().any(|pattern| glob(pattern, &name));
                let excluded = args.excludes.iter().any(|pattern| glob(pattern, &name));
                if wanted && matches && !excluded {
                    found.push((entry.path(), metadata));
                }
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    let matched = i64::try_from(found.len()).unwrap_or(i64::MAX);
    let files = found
        .into_iter()
        .map(|(path, metadata)| {
            let kind = metadata.file_type();
            map(vec![
                ("path", Data::Str(path.display().to_string())),
                (
                    "mode",
                    Data::Str(format!("{:04o}", metadata.mode() & 0o7777)),
                ),
                ("isdir", Data::Bool(kind.is_dir())),
                ("isreg", Data::Bool(kind.is_file())),
                ("islnk", Data::Bool(kind.is_symlink())),
                (
                    "size",
                    Data::Int(i64::try_from(metadata.len()).unwrap_or(i64::MAX)),
                ),
                ("mtime", Data::Float(mtime(&metadata))),
                ("uid", Data::Int(i64::from(metadata.uid()))),
                ("gid", Data::Int(i64::from(metadata.gid()))),
            ])
        })
        .collect();
    Ok(read_outcome(map(vec![
        ("files", Data::List(files)),
        ("matched", Data::Int(matched)),
        ("examined", Data::Int(examined)),
    ])))
}

fn mtime(metadata: &fs::Metadata) -> f64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0.0, |elapsed| elapsed.as_secs_f64())
}

fn read_outcome(data: Data) -> Outcome {
    Outcome {
        changed: false,
        failed: false,
        skipped: None,
        changes: Vec::new(),
        data,
    }
}

pub fn glob(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    matches(&pattern, &name)
}

fn matches(pattern: &[char], name: &[char]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some(('*', rest)) => {
            (0..=name.len()).any(|skip| matches(rest, name.get(skip..).unwrap_or_default()))
        }
        Some(('?', rest)) => name
            .split_first()
            .is_some_and(|(_, tail)| matches(rest, tail)),
        Some(('[', rest)) => {
            let Some(close) = rest.iter().skip(1).position(|c| *c == ']').map(|at| at + 1) else {
                return name.first() == Some(&'[')
                    && matches(rest, name.get(1..).unwrap_or_default());
            };
            let (set, tail) = rest.split_at(close);
            let tail = tail.get(1..).unwrap_or_default();
            let (negated, set) = match set.split_first() {
                Some(('!' | '^', inner)) => (true, inner),
                _ => (false, set),
            };
            let Some((first, rest_name)) = name.split_first() else {
                return false;
            };
            let mut hit = false;
            let mut index = 0;
            while let Some(c) = set.get(index) {
                if set.get(index + 1) == Some(&'-') {
                    if let Some(end) = set.get(index + 2) {
                        hit |= (*c..=*end).contains(first);
                        index += 3;
                        continue;
                    }
                }
                hit |= c == first;
                index += 1;
            }
            hit != negated && matches(tail, rest_name)
        }
        Some((c, rest)) => name
            .split_first()
            .is_some_and(|(first, tail)| first == c && matches(rest, tail)),
    }
}

#[cfg(test)]
mod tests {
    use ember_protocol::Data;

    use super::{FindArgs, Kind, SlurpArgs, StatArgs, find, glob, slurp, stat};

    fn field<'a>(data: &'a Data, path: &str) -> &'a Data {
        path.split('.').fold(data, |data, key| match data {
            Data::Map(fields) => fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value)
                .unwrap_or_else(|| panic!("no {key} in {data:?}")),
            _ => panic!("{key} is not in a map"),
        })
    }

    #[test]
    fn globs_match_like_a_shell() {
        assert!(glob("scsi-0HC_Volume_*", "scsi-0HC_Volume_12345"));
        assert!(!glob("scsi-0HC_Volume_*", "scsi-0HC_Other"));
        assert!(glob("*.log", "a.log"));
        assert!(glob("?.log", "a.log"));
        assert!(!glob("?.log", "ab.log"));
        assert!(glob("[a-c]x", "bx"));
        assert!(!glob("[!a-c]x", "bx"));
        assert!(glob(".staging", ".staging"));
    }

    #[test]
    fn stat_describes_files_links_and_missing_paths() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        std::fs::write(&file, "hello").unwrap();
        std::os::unix::fs::symlink("f", dir.path().join("l")).unwrap();
        let path = |name: &str| dir.path().join(name).display().to_string();
        let outcome = stat(
            &StatArgs {
                path: path("f"),
                follow: false,
                checksum: true,
            },
            None,
        )
        .unwrap();
        assert_eq!(field(&outcome.data, "stat.exists"), &Data::Bool(true));
        assert_eq!(field(&outcome.data, "stat.isreg"), &Data::Bool(true));
        assert_eq!(field(&outcome.data, "stat.size"), &Data::Int(5));
        assert_eq!(
            field(&outcome.data, "stat.checksum"),
            &Data::Str(
                "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824".to_owned()
            )
        );
        let outcome = stat(
            &StatArgs {
                path: path("l"),
                ..StatArgs::default()
            },
            None,
        )
        .unwrap();
        assert_eq!(field(&outcome.data, "stat.islnk"), &Data::Bool(true));
        assert_eq!(
            field(&outcome.data, "stat.lnk_target"),
            &Data::Str("f".to_owned())
        );
        assert_eq!(
            field(&outcome.data, "stat.lnk_source"),
            &Data::Str(path("f"))
        );
        let outcome = stat(
            &StatArgs {
                path: path("none"),
                ..StatArgs::default()
            },
            None,
        )
        .unwrap();
        assert_eq!(field(&outcome.data, "stat.exists"), &Data::Bool(false));
    }

    #[test]
    fn slurp_reads_base64_and_refuses_directories() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("v"), "1.2.3\n").unwrap();
        let src = |name: &str| SlurpArgs {
            src: dir.path().join(name).display().to_string(),
        };
        let outcome = slurp(&src("v"), None).unwrap();
        assert_eq!(
            field(&outcome.data, "content"),
            &Data::Str("MS4yLjMK".to_owned())
        );
        assert!(
            slurp(&src(""), None)
                .unwrap_err()
                .ends_with("is a directory")
        );
        assert!(
            slurp(&src("none"), None)
                .unwrap_err()
                .starts_with("cannot read")
        );
    }

    #[test]
    fn find_filters_by_type_pattern_and_exclusion() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["r1", "r2", ".staging", "r3/inner"] {
            std::fs::create_dir_all(dir.path().join(name)).unwrap();
        }
        std::fs::write(dir.path().join("note.txt"), "").unwrap();
        let args = FindArgs {
            paths: vec![dir.path().display().to_string()],
            kind: Kind::Directory,
            excludes: vec!["r2".to_owned()],
            hidden: true,
            ..FindArgs::default()
        };
        let outcome = find(&args, None).unwrap();
        let Data::List(files) = field(&outcome.data, "files") else {
            panic!("files is a list");
        };
        let names: Vec<String> = files
            .iter()
            .map(|file| match field(file, "path") {
                Data::Str(path) => path.rsplit('/').next().unwrap().to_owned(),
                _ => String::new(),
            })
            .collect();
        assert_eq!(names, [".staging", "r1", "r3"]);
    }
}
