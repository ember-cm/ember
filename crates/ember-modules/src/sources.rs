use ember_protocol::{Change, Text};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use ember_model::{Error, Node, Value};
use ember_protocol::Data;
use serde::{Deserialize, Serialize};

use crate::apt::run_apt;
use crate::args::{fields, text};
use crate::copy::replace;
use crate::file::Meta;
use crate::{Outcome, map};

pub const NAME: &str = "apt_repository";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub repo: String,
    pub filename: String,
    pub present: bool,
    pub update_cache: bool,
    pub mode: u32,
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

fn normalize(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn uri(repo: &str) -> Option<&str> {
    let rest = repo
        .strip_prefix("deb-src ")
        .or(repo.strip_prefix("deb "))?
        .trim_start();
    let rest = match rest.strip_prefix('[') {
        Some(options) => options.split_once(']')?.1.trim_start(),
        None => rest,
    };
    rest.split_whitespace().next()
}

fn derived_name(uri: &str) -> String {
    let without_scheme = uri.split_once("://").map_or(uri, |(_, rest)| rest);
    let name: String = without_scheme
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' {
                character
            } else {
                '_'
            }
        })
        .collect();
    name.trim_matches('_').to_owned()
}

pub fn from_node(node: &Node) -> Result<Args, Error> {
    if let Value::Map(entries) = &node.value {
        for key in [
            "codename",
            "update_cache_retries",
            "install_python_apt",
            "validate_certs",
        ] {
            if let Some(value) = entries.get(key) {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("`{NAME}` has no argument `{key}`"),
                ));
            }
        }
    }
    let entries = fields(
        NAME,
        node,
        &["repo", "filename", "state", "update_cache", "mode"],
    )?;
    let repo_node = entries
        .get("repo")
        .ok_or_else(|| Error::new(node.origin.clone(), format!("`{NAME}` needs `repo`")))?;
    let repo = normalize(&text(repo_node, "repo")?);
    if repo.starts_with("ppa:") {
        return Err(Error::new(
            repo_node.origin.clone(),
            "PPAs are not supported; give the full `deb` line",
        ));
    }
    let Some(found) =
        uri(&repo).filter(|uri| uri.contains(':') && repo.split_whitespace().count() >= 3)
    else {
        return Err(Error::new(
            repo_node.origin.clone(),
            "`repo` must be a one-line source such as `deb [signed-by=/usr/share/keyrings/x.gpg] https://example.org/debian bookworm main`",
        ));
    };
    if repo.contains('\n') {
        return Err(Error::new(
            repo_node.origin.clone(),
            "`repo` must be one line",
        ));
    }
    let filename = match entries.get("filename") {
        Some(name_node) => {
            let name = text(name_node, "filename")?;
            let name = name.strip_suffix(".list").unwrap_or(&name).to_owned();
            let valid = !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
                && !name.starts_with('.');
            if !valid {
                return Err(Error::new(
                    name_node.origin.clone(),
                    format!("`{name}` is not a valid file name"),
                )
                .hint("use letters, digits, `_`, `-` and `.`"));
            }
            name
        }
        None => derived_name(found),
    };
    let present = match entries.get("state") {
        None => true,
        Some(state) => match text(state, "state")?.as_str() {
            "present" => true,
            "absent" => false,
            other => {
                return Err(Error::new(
                    state.origin.clone(),
                    format!("`state` cannot be `{other}`"),
                )
                .hint("it is one of present, absent"));
            }
        },
    };
    let mode = match entries.get("mode") {
        None => 0o644,
        Some(mode) => crate::file::parse_mode(mode)?,
    };
    Ok(Args {
        repo,
        filename,
        present,
        update_cache: entries
            .get("update_cache")
            .map(|node| flag(node, "update_cache"))
            .transpose()?
            .unwrap_or(true),
        mode,
    })
}

fn source_files(root: &Path) -> Vec<PathBuf> {
    let mut files = vec![root.join("etc/apt/sources.list")];
    if let Ok(entries) = fs::read_dir(root.join("etc/apt/sources.list.d")) {
        let mut found: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "list")
            })
            .collect();
        found.sort();
        files.extend(found);
    }
    files
}

fn read(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(content) => Ok(Some(content)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("cannot read `{}`: {error}", path.display())),
    }
}

fn shown(root: &Path, path: &Path) -> String {
    Path::new("/")
        .join(path.strip_prefix(root).unwrap_or(path))
        .display()
        .to_string()
}

pub fn run(args: &Args, check: bool) -> Result<Outcome, String> {
    run_in(args, check, Path::new("/"), &|| {
        run_apt(&["-q".to_owned(), "update".to_owned()]).map(|_| ())
    })
}

fn run_in(
    args: &Args,
    check: bool,
    root: &Path,
    update: &dyn Fn() -> Result<(), String>,
) -> Result<Outcome, String> {
    let target = root
        .join("etc/apt/sources.list.d")
        .join(format!("{}.list", args.filename));
    let mut writes: Vec<(PathBuf, Option<String>, Option<Meta>)> = Vec::new();
    let mut changes = Vec::new();
    if args.present {
        let before = read(&target)?;
        let has = |content: &str| content.lines().any(|line| normalize(line) == args.repo);
        let elsewhere = source_files(root)
            .into_iter()
            .filter(|path| *path != target)
            .find(|path| {
                read(path)
                    .ok()
                    .flatten()
                    .is_some_and(|content| has(&content))
            });
        if let Some(path) = elsewhere {
            if before.as_deref().is_none_or(|content| !has(content)) {
                return Ok(Outcome {
                    changed: false,
                    failed: false,
                    skipped: None,
                    changes: Vec::new(),
                    data: data(args, &shown(root, &path), false),
                });
            }
        }
        match &before {
            Some(content) if has(content) => {}
            Some(content) => {
                let mut after = content.clone();
                if !after.is_empty() && !after.ends_with('\n') {
                    after.push('\n');
                }
                after.push_str(&args.repo);
                after.push('\n');
                let meta = fs::metadata(&target).ok().map(|meta| Meta {
                    uid: Some(meta.uid()),
                    gid: Some(meta.gid()),
                    mode: Some(meta.mode() & 0o7777),
                });
                writes.push((target.clone(), Some(after), meta));
                changes.push(Change::add(
                    "add",
                    Text::new()
                        .plain("the source to ")
                        .path(shown(root, &target)),
                ));
            }
            None => {
                writes.push((target.clone(), Some(format!("{}\n", args.repo)), None));
                changes.push(Change::add(
                    "create",
                    Text::new()
                        .path(shown(root, &target))
                        .plain(" with the source"),
                ));
            }
        }
        if let Ok(meta) = fs::metadata(&target) {
            if meta.mode() & 0o7777 != args.mode && writes.is_empty() {
                changes.push(Change::update(
                    "change",
                    Text::new().path(shown(root, &target)).detail(format!(
                        "mode {:04o} -> {:04o}",
                        meta.mode() & 0o7777,
                        args.mode
                    )),
                ));
                writes.push((target.clone(), before.clone(), None));
            }
        }
    } else {
        for path in source_files(root) {
            let Some(content) = read(&path)? else {
                continue;
            };
            let kept: Vec<&str> = content
                .lines()
                .filter(|line| normalize(line) != args.repo)
                .collect();
            if kept.len() == content.lines().count() {
                continue;
            }
            let is_target = path == target;
            let empty = kept.iter().all(|line| line.trim().is_empty());
            if is_target && empty {
                changes.push(Change::remove(
                    "remove",
                    Text::new().path(shown(root, &path)),
                ));
                writes.push((path, None, None));
            } else {
                changes.push(Change::remove(
                    "remove",
                    Text::new()
                        .plain("the source from ")
                        .path(shown(root, &path)),
                ));
                let mut after = kept.join("\n");
                after.push('\n');
                writes.push((path, Some(after), None));
            }
        }
    }
    let changed = !changes.is_empty();
    let mut cache_updated = false;
    if changed && args.update_cache {
        changes.push(Change::update("update", "the package lists"));
    }
    if !check {
        for (path, content, meta) in &writes {
            match content {
                None => fs::remove_file(path).map_err(|error| {
                    become_hint(format!("cannot remove `{}`: {error}", path.display()))
                })?,
                Some(content) => {
                    let current = meta.unwrap_or(Meta {
                        uid: None,
                        gid: None,
                        mode: Some(args.mode),
                    });
                    let target_meta = Meta {
                        mode: Some(args.mode),
                        ..current
                    };
                    replace(path, content.as_bytes(), target_meta, None).map_err(become_hint)?;
                }
            }
        }
        if changed && args.update_cache {
            update()?;
            cache_updated = true;
        }
    }
    let mut outcome_data = data(args, &shown(root, &target), cache_updated);
    if let Data::Map(entries) = &mut outcome_data {
        entries.push((
            "changed_files".to_owned(),
            Data::Int(i64::try_from(writes.len()).unwrap_or(0)),
        ));
    }
    Ok(Outcome {
        changed,
        failed: false,
        skipped: None,
        changes,
        data: outcome_data,
    })
}

fn become_hint(message: String) -> String {
    if message.contains("Permission denied") && !message.contains("become") {
        format!("{message} (run the task with `become: true`)")
    } else {
        message
    }
}

fn data(args: &Args, path: &str, cache_updated: bool) -> Data {
    map(vec![
        ("repo", Data::Str(args.repo.clone())),
        ("path", Data::Str(path.to_owned())),
        (
            "state",
            Data::Str(if args.present { "present" } else { "absent" }.to_owned()),
        ),
        ("cache_updated", Data::Bool(cache_updated)),
    ])
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::Path;

    use super::{Args, from_node, run_in};

    const NGINX: &str = "deb [signed-by=/usr/share/keyrings/nginx.asc] https://nginx.org/packages/debian bookworm nginx";

    fn root() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("etc/apt/sources.list.d")).unwrap();
        std::fs::write(
            root.path().join("etc/apt/sources.list"),
            "deb http://deb.debian.org/debian bookworm main\n",
        )
        .unwrap();
        root
    }

    fn args(filename: &str, present: bool) -> Args {
        Args {
            repo: NGINX.to_owned(),
            filename: filename.to_owned(),
            present,
            update_cache: true,
            mode: 0o644,
        }
    }

    fn run(args: &Args, check: bool, root: &Path, updates: &Cell<u32>) -> super::Outcome {
        run_in(args, check, root, &|| {
            updates.set(updates.get() + 1);
            Ok(())
        })
        .unwrap()
    }

    #[test]
    fn adds_and_removes_a_source() {
        let root = root();
        let updates = Cell::new(0);
        let file = root.path().join("etc/apt/sources.list.d/nginx-org.list");
        let checked = run(&args("nginx-org", true), true, root.path(), &updates);
        assert_eq!(
            checked.changes,
            [
                "create /etc/apt/sources.list.d/nginx-org.list with the source",
                "update the package lists"
            ]
        );
        assert!(!file.exists());
        assert_eq!(updates.get(), 0);
        run(&args("nginx-org", true), false, root.path(), &updates);
        assert_eq!(updates.get(), 1);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("{NGINX}\n")
        );
        let again = run(&args("nginx-org", true), false, root.path(), &updates);
        assert!(!again.changed);
        let removed = run(&args("nginx-org", false), false, root.path(), &updates);
        assert_eq!(
            removed.changes,
            [
                "remove /etc/apt/sources.list.d/nginx-org.list",
                "update the package lists"
            ]
        );
        assert!(!file.exists());
    }

    #[test]
    fn a_source_listed_elsewhere_is_left_alone() {
        let root = root();
        let updates = Cell::new(0);
        std::fs::write(
            root.path().join("etc/apt/sources.list.d/other.list"),
            format!("{}\n", NGINX.replace(' ', "  ")),
        )
        .unwrap();
        let outcome = run(&args("nginx-org", true), false, root.path(), &updates);
        assert!(!outcome.changed);
        assert_eq!(updates.get(), 0);
    }

    #[test]
    fn reads_arguments() {
        let parse = |yaml: &str| {
            from_node(&ember_yaml::load(yaml, "t.yml").unwrap()).map_err(|error| error.to_string())
        };
        let parsed =
            parse("repo: deb https://download.docker.com/linux/debian bookworm stable\n").unwrap();
        assert_eq!(parsed.filename, "download_docker_com_linux_debian");
        assert!(parsed.update_cache);
        let named = parse(&format!(
            "repo: '{NGINX}'\nfilename: nginx-org.list\nupdate_cache: false\n"
        ))
        .unwrap();
        assert_eq!(named.filename, "nginx-org");
        for (yaml, message) in [
            ("repo: ppa:foo/bar\n", "PPAs are not supported"),
            ("repo: https://example.org\n", "must be a one-line source"),
            (
                "repo: deb https://x.org/d bookworm main\nfilename: ../evil\n",
                "not a valid file name",
            ),
            (
                "repo: deb https://x.org/d bookworm main\ncodename: bookworm\n",
                "has no argument `codename`",
            ),
        ] {
            let error = parse(yaml).unwrap_err();
            assert!(error.contains(message), "{yaml}: {error}");
        }
    }
}
