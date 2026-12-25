use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use ember_model::{Error, Node, Value};
use ember_protocol::{Change, Data, Text};
use serde::{Deserialize, Serialize};

use crate::args::{fields, text};
use crate::copy::replace;
use crate::file::Meta;
use crate::{Outcome, map};

pub const NAME: &str = "deb822_repository";
const KEYRINGS: &str = "etc/apt/keyrings";
const KEY_LIMIT: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Key {
    Url(String),
    Inline(String),
    Path(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub name: String,
    pub filename: String,
    pub fields: Vec<(String, String)>,
    pub key: Option<Key>,
    pub present: bool,
    pub mode: u32,
}

const LISTS: &[(&str, &str)] = &[
    ("types", "Types"),
    ("uris", "URIs"),
    ("suites", "Suites"),
    ("components", "Components"),
    ("architectures", "Architectures"),
    ("languages", "Languages"),
    ("targets", "Targets"),
];

const FLAGS: &[(&str, &str)] = &[
    ("pdiffs", "PDiffs"),
    ("by_hash", "By-Hash"),
    ("allow_insecure", "Allow-Insecure"),
    ("allow_weak", "Allow-Weak"),
    ("allow_downgrade_to_insecure", "Allow-Downgrade-To-Insecure"),
    ("trusted", "Trusted"),
    ("check_valid_until", "Check-Valid-Until"),
    ("check_date", "Check-Date"),
    ("enabled", "Enabled"),
];

const VALUES: &[(&str, &str)] = &[
    ("date_max_future", "Date-Max-Future"),
    ("inrelease_path", "InRelease-Path"),
];

fn words(node: &Node, key: &str) -> Result<Vec<String>, Error> {
    let items: Vec<&Node> = match &node.value {
        Value::List(items) => items.iter().collect(),
        _ => vec![node],
    };
    let mut found = Vec::new();
    for item in items {
        let word = match &item.value {
            Value::Str(word) => word.clone(),
            Value::Int(number) => number.to_string(),
            _ => {
                return Err(Error::new(
                    item.origin.clone(),
                    format!("`{key}` must be a word or a list of words"),
                ));
            }
        };
        if word.is_empty() || word.contains(char::is_whitespace) {
            return Err(Error::new(
                item.origin.clone(),
                format!("each entry in `{key}` must be one word, not `{word}`"),
            ));
        }
        found.push(word);
    }
    Ok(found)
}

pub fn arguments() -> Vec<&'static str> {
    let mut known = vec!["name", "filename", "signed_by", "state", "mode"];
    known.extend(LISTS.iter().chain(FLAGS).chain(VALUES).map(|(key, _)| *key));
    known
}

pub fn from_node(node: &Node) -> Result<Args, Error> {
    let entries = fields(NAME, node, &arguments())?;
    let needed = |key: &str| {
        entries
            .get(key)
            .ok_or_else(|| Error::new(node.origin.clone(), format!("`{NAME}` needs `{key}`")))
    };
    let name_node = needed("name")?;
    let name = text(name_node, "name")?;
    if name.is_empty() || name.contains('\n') {
        return Err(Error::new(
            name_node.origin.clone(),
            "`name` must be one non-empty line",
        ));
    }
    let filename = match entries.get("filename") {
        Some(found) => {
            let filename = text(found, "filename")?;
            let valid = !filename.is_empty()
                && filename
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c));
            if !valid {
                return Err(Error::new(
                    found.origin.clone(),
                    "`filename` may only use letters, digits, `_`, `-` and `.`",
                ));
            }
            filename
        }
        None => name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "_-.".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect(),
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
    let mut lines = vec![("X-Repolib-Name".to_owned(), name.clone())];
    for (key, field) in LISTS {
        let found = match entries.get(*key) {
            Some(value) => words(value, key)?,
            None if *key == "types" => vec!["deb".to_owned()],
            None => Vec::new(),
        };
        if *key == "types"
            && let Some(bad) = found
                .iter()
                .find(|kind| !["deb", "deb-src"].contains(&kind.as_str()))
        {
            return Err(Error::new(
                node.origin.clone(),
                format!("`types` cannot contain `{bad}`"),
            )
            .hint("it is deb, deb-src or both"));
        }
        if !found.is_empty() {
            lines.push(((*field).to_owned(), found.join(" ")));
        }
    }
    let listed = |field: &str| {
        lines
            .iter()
            .find(|(key, _)| key == field)
            .map(|(_, value)| value.clone())
    };
    if present {
        for (key, field) in [("uris", "URIs"), ("suites", "Suites")] {
            if listed(field).is_none() {
                return Err(Error::new(
                    node.origin.clone(),
                    format!("`{NAME}` needs `{key}`"),
                ));
            }
        }
        let exact = listed("Suites")
            .is_some_and(|suites| suites.split(' ').all(|suite| suite.ends_with('/')));
        if !exact && listed("Components").is_none() {
            return Err(
                Error::new(node.origin.clone(), format!("`{NAME}` needs `components`"))
                    .hint("only suites that are paths ending in `/` go without components"),
            );
        }
    }
    for (key, field) in FLAGS {
        if let Some(value) = entries.get(*key) {
            let Value::Bool(on) = value.value else {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("`{key}` must be true or false"),
                ));
            };
            lines.push((
                (*field).to_owned(),
                if on { "yes" } else { "no" }.to_owned(),
            ));
        }
    }
    for (key, field) in VALUES {
        if let Some(value) = entries.get(*key) {
            let found = words(value, key)?;
            lines.push(((*field).to_owned(), found.join(" ")));
        }
    }
    let key = match entries.get("signed_by") {
        None => None,
        Some(found) => {
            let given = text(found, "signed_by")?;
            let trimmed = given.trim();
            Some(if trimmed.starts_with("-----BEGIN PGP") {
                Key::Inline(trimmed.to_owned())
            } else if trimmed.starts_with("https://") {
                Key::Url(trimmed.to_owned())
            } else if trimmed.starts_with('/') && !trimmed.contains(char::is_whitespace) {
                Key::Path(trimmed.to_owned())
            } else {
                return Err(Error::new(
                    found.origin.clone(),
                    "`signed_by` must be an https URL, an absolute path or a PGP key block",
                ));
            })
        }
    };
    let mode = match entries.get("mode") {
        None => 0o644,
        Some(mode) => crate::file::parse_mode(mode)?,
    };
    Ok(Args {
        name,
        filename,
        fields: lines,
        key,
        present,
        mode,
    })
}

pub(crate) fn render(args: &Args, key_path: Option<&str>) -> String {
    let mut out = String::new();
    for (field, value) in &args.fields {
        out.push_str(&format!("{field}: {value}\n"));
    }
    match (&args.key, key_path) {
        (Some(Key::Inline(block)), _) => {
            out.push_str("Signed-By:\n");
            for line in block.lines() {
                if line.trim().is_empty() {
                    out.push_str(" .\n");
                } else {
                    out.push_str(&format!(" {line}\n"));
                }
            }
        }
        (Some(Key::Path(path)), _) => out.push_str(&format!("Signed-By: {path}\n")),
        (Some(Key::Url(_)), Some(path)) => out.push_str(&format!("Signed-By: {path}\n")),
        _ => {}
    }
    out
}

fn shown(root: &Path, path: &Path) -> String {
    Path::new("/")
        .join(path.strip_prefix(root).unwrap_or(path))
        .display()
        .to_string()
}

fn hinted(message: String) -> String {
    if message.contains("Permission denied") && !message.contains("become") {
        format!("{message} (run the task with `become: true`)")
    } else {
        message
    }
}

fn mode_of(path: &Path) -> Option<u32> {
    fs::metadata(path).ok().map(|meta| meta.mode() & 0o7777)
}

pub fn run(args: &Args, check: bool) -> Result<Outcome, String> {
    run_in(args, check, Path::new("/"), &|url| {
        crate::download(url, None, KEY_LIMIT)
    })
}

fn run_in(
    args: &Args,
    check: bool,
    root: &Path,
    fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<Outcome, String> {
    let dest = root
        .join("etc/apt/sources.list.d")
        .join(format!("{}.sources", args.filename));
    let keys = [
        root.join(KEYRINGS).join(format!("{}.asc", args.filename)),
        root.join(KEYRINGS).join(format!("{}.gpg", args.filename)),
    ];
    let mut changes = Vec::new();
    let mut key_file = None;
    if !args.present {
        for path in std::iter::once(&dest).chain(&keys) {
            if path.exists() {
                changes.push(Change::remove(
                    "remove",
                    Text::new().path(shown(root, path)),
                ));
                if !check {
                    fs::remove_file(path).map_err(|error| {
                        hinted(format!("cannot remove `{}`: {error}", shown(root, path)))
                    })?;
                }
            }
        }
        return Ok(outcome(
            changes,
            args,
            &shown(root, &dest),
            None,
            String::new(),
        ));
    }
    if let Some(Key::Url(url)) = &args.key {
        let existing = keys.iter().find(|path| path.exists());
        if check {
            let path = existing.unwrap_or(&keys[0]);
            if existing.is_none() {
                changes.push(Change::add(
                    "download",
                    Text::new().plain("the key to ").path(shown(root, path)),
                ));
            }
            key_file = Some(shown(root, path));
        } else {
            let bytes = fetch(url)?;
            let armored = bytes.starts_with(b"-----BEGIN PGP");
            if !armored && bytes.first().is_none_or(|first| first & 0x80 == 0) {
                return Err(format!("`{url}` does not look like a PGP key"));
            }
            let path = if armored { &keys[0] } else { &keys[1] };
            let before = fs::read(path).ok();
            if before.as_deref() != Some(bytes.as_slice()) || mode_of(path) != Some(0o644) {
                changes.push(if before.is_some() {
                    Change::update(
                        "update",
                        Text::new().plain("the key in ").path(shown(root, path)),
                    )
                } else {
                    Change::add(
                        "download",
                        Text::new().plain("the key to ").path(shown(root, path)),
                    )
                });
                if let Some(dir) = path.parent() {
                    fs::create_dir_all(dir).map_err(|error| {
                        hinted(format!("cannot create `{}`: {error}", shown(root, dir)))
                    })?;
                }
                let meta = Meta {
                    uid: None,
                    gid: None,
                    mode: Some(0o644),
                };
                replace(path, &bytes, meta, None).map_err(hinted)?;
            }
            key_file = Some(shown(root, path));
        }
    }
    let content = render(args, key_file.as_deref());
    let before = fs::read_to_string(&dest).ok();
    let shown_dest = shown(root, &dest);
    let differs = before.as_deref() != Some(content.as_str());
    let mode = mode_of(&dest);
    if differs {
        changes.push(match before {
            Some(_) => Change::update("update", Text::new().path(&shown_dest)),
            None => Change::add("create", Text::new().path(&shown_dest)),
        });
    } else if let Some(mode) = mode.filter(|mode| *mode != args.mode) {
        changes.push(Change::update(
            "change",
            Text::new()
                .path(&shown_dest)
                .detail(format!("mode {mode:04o} -> {:04o}", args.mode)),
        ));
    }
    if (differs || mode != Some(args.mode)) && !check {
        let meta = Meta {
            uid: None,
            gid: None,
            mode: Some(args.mode),
        };
        replace(&dest, content.as_bytes(), meta, None).map_err(hinted)?;
    }
    Ok(outcome(changes, args, &shown_dest, key_file, content))
}

fn outcome(
    changes: Vec<Change>,
    args: &Args,
    dest: &str,
    key: Option<String>,
    repo: String,
) -> Outcome {
    Outcome {
        changed: !changes.is_empty(),
        failed: false,
        skipped: None,
        changes,
        data: map(vec![
            ("dest", Data::Str(dest.to_owned())),
            ("repo", Data::Str(repo)),
            ("key_filename", key.map_or(Data::Null, Data::Str)),
            (
                "state",
                Data::Str(if args.present { "present" } else { "absent" }.to_owned()),
            ),
        ]),
    }
}

#[cfg(test)]
mod tests {
    use super::{Args, from_node, render, run_in};
    use std::path::Path;

    fn parse(yaml: &str) -> Result<Args, String> {
        from_node(&ember_yaml::load(yaml, "t.yml").unwrap()).map_err(|error| error.to_string())
    }

    const DOCKER: &str = "name: docker\nuris: https://download.example.org/linux/debian\nsuites: [trixie]\ncomponents: stable\narchitectures: amd64\n";

    #[test]
    fn sources_files_are_written_in_deb822_form() {
        let args = parse(&format!(
            "{DOCKER}signed_by: /usr/share/keyrings/docker.gpg\nenabled: false\n"
        ))
        .unwrap();
        assert_eq!(
            render(&args, None),
            "X-Repolib-Name: docker\nTypes: deb\nURIs: https://download.example.org/linux/debian\nSuites: trixie\nComponents: stable\nArchitectures: amd64\nEnabled: no\nSigned-By: /usr/share/keyrings/docker.gpg\n"
        );
        let inline = parse(&format!(
            "{DOCKER}signed_by: |\n  -----BEGIN PGP PUBLIC KEY BLOCK-----\n\n  abc\n  -----END PGP PUBLIC KEY BLOCK-----\n"
        ))
        .unwrap();
        assert!(render(&inline, None).ends_with(
            "Signed-By:\n -----BEGIN PGP PUBLIC KEY BLOCK-----\n .\n abc\n -----END PGP PUBLIC KEY BLOCK-----\n"
        ));
    }

    #[test]
    fn keys_are_downloaded_and_files_change_only_when_needed() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("etc/apt/sources.list.d")).unwrap();
        let args = parse(&format!(
            "{DOCKER}signed_by: https://download.example.org/gpg\n"
        ))
        .unwrap();
        let key = b"-----BEGIN PGP PUBLIC KEY BLOCK-----\nabc\n".to_vec();
        let fetch = |url: &str| {
            assert_eq!(url, "https://download.example.org/gpg");
            Ok(key.clone())
        };
        let checked = run_in(&args, true, root.path(), &fetch).unwrap();
        assert_eq!(
            checked.changes,
            [
                "download the key to /etc/apt/keyrings/docker.asc",
                "create /etc/apt/sources.list.d/docker.sources"
            ]
        );
        assert!(!root.path().join("etc/apt/keyrings").exists());
        let done = run_in(&args, false, root.path(), &fetch).unwrap();
        assert!(done.changed);
        let written =
            std::fs::read_to_string(root.path().join("etc/apt/sources.list.d/docker.sources"))
                .unwrap();
        assert!(
            written.ends_with("Signed-By: /etc/apt/keyrings/docker.asc\n"),
            "{written}"
        );
        assert_eq!(
            std::fs::read(root.path().join("etc/apt/keyrings/docker.asc")).unwrap(),
            key
        );
        assert!(!run_in(&args, false, root.path(), &fetch).unwrap().changed);
        assert!(!run_in(&args, true, root.path(), &fetch).unwrap().changed);
        let gone = parse("name: docker\nstate: absent\n").unwrap();
        let removed = run_in(&gone, false, root.path(), &fetch).unwrap();
        assert_eq!(removed.changes.len(), 2);
        assert!(!Path::new(&root.path().join("etc/apt/keyrings/docker.asc")).exists());
        assert!(!run_in(&gone, false, root.path(), &fetch).unwrap().changed);
        let html = |_: &str| Ok(b"<html>".to_vec());
        assert!(
            run_in(&args, false, root.path(), &html)
                .unwrap_err()
                .contains("does not look like a PGP key")
        );
    }

    #[test]
    fn reads_arguments() {
        assert_eq!(
            parse("name: My Repo\nstate: absent\n").unwrap().filename,
            "My_Repo"
        );
        for (yaml, message) in [
            ("uris: x\n", "needs `name`"),
            ("name: a\nsuites: x\ncomponents: main\n", "needs `uris`"),
            (
                "name: a\nuris: https://x\nsuites: x\n",
                "needs `components`",
            ),
            (
                "name: a\nuris: https://x\nsuites: x\ncomponents: main\ntypes: rpm\n",
                "cannot contain `rpm`",
            ),
            (
                "name: a\nuris: https://x\nsuites: x\ncomponents: 'main contrib'\n",
                "must be one word",
            ),
            (
                "name: a\nuris: https://x\nsuites: x\ncomponents: main\nsigned_by: http://x/key\n",
                "must be an https URL",
            ),
            (
                "name: a\nfilename: a/b\nstate: absent\n",
                "`filename` may only use",
            ),
            (
                "name: a\nuris: https://x\nsuites: x\ncomponents: main\nenabled: 1\n",
                "must be true or false",
            ),
        ] {
            let error = parse(yaml).unwrap_err();
            assert!(error.contains(message), "{yaml}: {error}");
        }
        assert!(parse("name: a\nuris: https://x\nsuites: ./\n").is_ok());
    }
}
