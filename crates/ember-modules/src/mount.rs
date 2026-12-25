use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use ember_model::{Error, Node, Value};
use ember_protocol::{Change, Data, Text};
use serde::{Deserialize, Serialize};

use crate::args::{fields, text};
use crate::copy::replace;
use crate::file::{Found, Meta, Overlay, change, follow};
use crate::process::program;
use crate::{Outcome, Stop, map};

pub const NAME: &str = "mount";

pub const ARGUMENTS: &[&str] = &[
    "path", "src", "fstype", "opts", "dump", "passno", "state", "fstab",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    #[default]
    Mounted,
    Present,
    Unmounted,
    Absent,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub src: String,
    pub fstype: String,
    pub opts: String,
    pub dump: u32,
    pub passno: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub path: String,
    pub entry: Option<Entry>,
    pub state: State,
    pub fstab: String,
}

pub fn from_node(node: &Node) -> Result<Args, Error> {
    let entries = fields(NAME, node, ARGUMENTS)?;
    let required = |key: &str| {
        entries
            .get(key)
            .ok_or_else(|| Error::new(node.origin.clone(), format!("`mount` needs `{key}`")))
    };
    let word = |key: &str, value: &Node| -> Result<String, Error> {
        let word = text(value, key)?;
        if word.is_empty() || word.contains(char::is_whitespace) {
            return Err(Error::new(
                value.origin.clone(),
                format!("`{key}` must be one word without spaces"),
            ));
        }
        Ok(word)
    };
    let absolute = |key: &str, value: &Node| -> Result<String, Error> {
        let path = text(value, key)?;
        if path.starts_with('/') {
            Ok(path)
        } else {
            Err(Error::new(
                value.origin.clone(),
                format!("`{key}` must be an absolute path"),
            ))
        }
    };
    let state_node = required("state")?;
    let state = match text(state_node, "state")?.as_str() {
        "mounted" => State::Mounted,
        "present" => State::Present,
        "unmounted" => State::Unmounted,
        "absent" => State::Absent,
        other => {
            return Err(Error::new(
                state_node.origin.clone(),
                format!("`state` must be mounted, present, unmounted or absent, not `{other}`"),
            ));
        }
    };
    let number = |key: &str| -> Result<u32, Error> {
        match entries.get(key) {
            None => Ok(0),
            Some(value) => match value.value {
                Value::Int(number) => u32::try_from(number).map_err(|_| {
                    Error::new(
                        value.origin.clone(),
                        format!("`{key}` must not be negative"),
                    )
                }),
                _ => Err(Error::new(
                    value.origin.clone(),
                    format!("`{key}` must be a number"),
                )),
            },
        }
    };
    let entry = match state {
        State::Mounted | State::Present => Some(Entry {
            src: word("src", required("src")?)?,
            fstype: word("fstype", required("fstype")?)?,
            opts: entries
                .get("opts")
                .map(|value| word("opts", value))
                .transpose()?
                .unwrap_or_else(|| "defaults".to_owned()),
            dump: number("dump")?,
            passno: number("passno")?,
        }),
        State::Unmounted | State::Absent => {
            for key in ["src", "fstype", "opts", "dump", "passno"] {
                if let Some(value) = entries.get(key) {
                    return Err(Error::new(
                        value.origin.clone(),
                        format!("`{key}` does not apply when `state` is unmounted or absent"),
                    ));
                }
            }
            None
        }
    };
    let path = absolute("path", required("path")?)?;
    if path.contains(char::is_whitespace) {
        return Err(Error::new(
            node.origin.clone(),
            "`path` must not contain spaces",
        ));
    }
    Ok(Args {
        path: path.trim_end_matches('/').to_owned(),
        entry,
        state,
        fstab: entries
            .get("fstab")
            .map(|value| absolute("fstab", value))
            .transpose()?
            .unwrap_or_else(|| "/etc/fstab".to_owned()),
    })
}

fn unescape(field: &str) -> String {
    field
        .replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\134", "\\")
}

fn line_entry<'a>(line: &'a str, path: &str) -> Option<Vec<&'a str>> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    if line.trim_start().starts_with('#') {
        return None;
    }
    match fields.get(1) {
        Some(found) if unescape(found).trim_end_matches('/') == path => Some(fields),
        _ => None,
    }
}

fn entry_of(fields: &[&str]) -> Entry {
    let get = |index: usize| fields.get(index).copied().unwrap_or_default().to_owned();
    let number = |index: usize| {
        fields
            .get(index)
            .and_then(|field| field.parse().ok())
            .unwrap_or(0)
    };
    Entry {
        src: get(0),
        fstype: get(2),
        opts: get(3),
        dump: number(4),
        passno: number(5),
    }
}

fn line_of(path: &str, entry: &Entry) -> String {
    format!(
        "{} {path} {} {} {} {}",
        entry.src, entry.fstype, entry.opts, entry.dump, entry.passno
    )
}

pub(crate) fn find(table: &str, path: &str) -> Option<Entry> {
    table
        .lines()
        .find_map(|line| line_entry(line, path))
        .map(|fields| entry_of(&fields))
}

pub(crate) fn with_entry(table: &str, path: &str, entry: &Entry) -> String {
    let wanted = line_of(path, entry);
    let mut found = false;
    let mut lines: Vec<String> = Vec::new();
    for line in table.lines() {
        match line_entry(line, path) {
            Some(_) if found => {}
            Some(fields) if entry_of(&fields) == *entry => {
                found = true;
                lines.push(line.to_owned());
            }
            Some(_) => {
                found = true;
                lines.push(wanted.clone());
            }
            None => lines.push(line.to_owned()),
        }
    }
    if !found {
        lines.push(wanted);
    }
    lines.join("\n") + "\n"
}

pub(crate) fn without_entry(table: &str, path: &str) -> String {
    let lines: Vec<&str> = table
        .lines()
        .filter(|line| line_entry(line, path).is_none())
        .collect();
    if lines.is_empty() {
        String::new()
    } else {
        lines.join("\n") + "\n"
    }
}

pub(crate) fn mounted(mounts: &str, path: &str) -> bool {
    mounts.lines().any(|line| line_entry(line, path).is_some())
}

fn differences(was: &Entry, wanted: &Entry) -> Vec<String> {
    let mut parts = Vec::new();
    for (what, before, after) in [
        ("src", &was.src, &wanted.src),
        ("fstype", &was.fstype, &wanted.fstype),
        ("opts", &was.opts, &wanted.opts),
    ] {
        if before != after {
            parts.push(change(what, Some(before.clone()), after.clone()));
        }
    }
    for (what, before, after) in [
        ("dump", was.dump, wanted.dump),
        ("passno", was.passno, wanted.passno),
    ] {
        if before != after {
            parts.push(change(what, Some(before.to_string()), after.to_string()));
        }
    }
    parts
}

#[derive(Debug)]
enum Step {
    Write(String),
    CreateDirectory,
    Mount(Entry),
    Remount(String),
    Unmount,
}

pub(crate) fn run(args: &Args, overlay: Option<&mut Overlay>) -> Result<Outcome, Stop> {
    let path = args.path.as_str();
    let fstab = Path::new(&args.fstab);
    let before = match fs::read_to_string(fstab) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(format!("cannot read `{}`: {error}", fstab.display()).into());
        }
    };
    let mounts = fs::read_to_string("/proc/self/mounts")
        .map_err(|error| format!("cannot read the mount table: {error}"))?;
    let is_mounted = mounted(&mounts, path);
    let was = find(&before, path);
    let mut changes = Vec::new();
    let mut steps = Vec::new();
    if is_mounted && matches!(args.state, State::Unmounted | State::Absent) {
        changes.push(Change::remove("unmount", Text::new().path(path)));
        steps.push(Step::Unmount);
    }
    let after = match &args.entry {
        Some(entry) => with_entry(&before, path, entry),
        None if args.state == State::Absent => without_entry(&before, path),
        None => before.clone(),
    };
    if after != before {
        changes.push(match (&was, &args.entry) {
            (None, Some(entry)) => Change::add(
                "add",
                Text::new()
                    .path(path)
                    .plain(" to ")
                    .path(fstab.display())
                    .detail(format!("{} {} {}", entry.src, entry.fstype, entry.opts)),
            ),
            (Some(was), Some(entry)) => {
                let mut text = Text::new().path(path).plain(" in ").path(fstab.display());
                for part in differences(was, entry) {
                    text = text.detail(part);
                }
                Change::update("update", text)
            }
            (_, None) => Change::remove(
                "remove",
                Text::new().path(path).plain(" from ").path(fstab.display()),
            ),
        });
        steps.push(Step::Write(after));
    }
    if let (State::Mounted, Some(entry)) = (args.state, &args.entry) {
        if !is_mounted {
            match follow(Path::new(path), overlay.as_deref())? {
                Found::Directory(_) => {}
                Found::Missing => {
                    changes.push(Change::add(
                        "create",
                        Text::new().plain("directory ").path(path),
                    ));
                    steps.push(Step::CreateDirectory);
                }
                other => {
                    return Err(format!(
                        "`{path}` is {}; a mount point must be a directory",
                        other.name()
                    )
                    .into());
                }
            }
            changes.push(Change::add(
                "mount",
                Text::new().path(&entry.src).plain(" on ").path(path),
            ));
            steps.push(Step::Mount(entry.clone()));
        } else if was.as_ref() != Some(entry) {
            changes.push(Change::update(
                "remount",
                Text::new().path(path).detail(&entry.opts),
            ));
            steps.push(Step::Remount(entry.opts.clone()));
        }
    }
    match overlay {
        Some(overlay) => {
            if steps
                .iter()
                .any(|step| matches!(step, Step::CreateDirectory))
            {
                overlay.record(Path::new(path), Found::Directory(Meta::created()), true);
            }
        }
        None => {
            for step in &steps {
                apply(step, path, fstab)?;
            }
        }
    }
    Ok(Outcome {
        changed: !changes.is_empty(),
        failed: false,
        skipped: None,
        changes,
        data: map(vec![
            ("path", Data::Str(path.to_owned())),
            ("fstab", Data::Str(args.fstab.clone())),
        ]),
    })
}

fn apply(step: &Step, path: &str, fstab: &Path) -> Result<(), String> {
    match step {
        Step::Write(content) => {
            let target = fs::metadata(fstab).map_or(
                Meta {
                    mode: Some(0o644),
                    ..Meta::created()
                },
                |metadata| Meta::of(&metadata),
            );
            replace(fstab, content.as_bytes(), target, None)
        }
        Step::CreateDirectory => {
            fs::create_dir_all(path).map_err(|error| format!("cannot create `{path}`: {error}"))
        }
        Step::Mount(entry) => program(
            "mount",
            &["-t", &entry.fstype, "-o", &entry.opts, &entry.src, path],
        )
        .map(drop),
        Step::Remount(opts) => {
            program("mount", &["-o", &format!("remount,{opts}"), path]).map(drop)
        }
        Step::Unmount => program("umount", &[path]).map(drop),
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, State, find, from_node, mounted, with_entry, without_entry};

    fn node(source: &str) -> ember_model::Node {
        ember_yaml::load(source, "tasks.yml").unwrap()
    }

    fn entry(opts: &str) -> Entry {
        Entry {
            src: "/dev/sdb".to_owned(),
            fstype: "ext4".to_owned(),
            opts: opts.to_owned(),
            dump: 0,
            passno: 2,
        }
    }

    #[test]
    fn arguments_are_checked() {
        let args = from_node(&node(
            "{path: /data/, src: /dev/sdb, fstype: ext4, opts: 'defaults,nofail', passno: 2, state: mounted}",
        ))
        .unwrap();
        assert_eq!(args.path, "/data");
        assert_eq!(args.state, State::Mounted);
        assert_eq!(args.entry, Some(entry("defaults,nofail")));
        assert_eq!(args.fstab, "/etc/fstab");
        let args = from_node(&node("{path: /data, state: absent}")).unwrap();
        assert_eq!(args.entry, None);
        let error = |source: &str| from_node(&node(source)).unwrap_err().to_string();
        assert!(error("{path: /data, src: x, fstype: ext4}").contains("needs `state`"));
        assert!(error("{path: /data, state: mounted, fstype: ext4}").contains("needs `src`"));
        assert!(error("{path: data, state: unmounted}").contains("absolute path"));
        assert!(error("{path: /data, state: absent, src: x}").contains("does not apply"));
        assert!(error("{path: /data, state: up}").contains("not `up`"));
        assert!(
            error("{path: /d, state: present, src: x, fstype: ext4, opts: 'a b'}")
                .contains("one word")
        );
        assert!(
            error("{path: /d, state: present, src: x, fstype: ext4, passno: -1}")
                .contains("negative")
        );
    }

    #[test]
    fn the_table_gets_one_line_per_mount_point() {
        let table = "# static file system information\nUUID=1 / ext4 errors=remount-ro 0 1\n";
        let added = with_entry(table, "/data", &entry("defaults"));
        assert_eq!(added, format!("{table}/dev/sdb /data ext4 defaults 0 2\n"));
        assert_eq!(with_entry(&added, "/data", &entry("defaults")), added);
        assert_eq!(find(&added, "/data"), Some(entry("defaults")));
        let changed = with_entry(&added, "/data", &entry("defaults,nofail"));
        assert_eq!(
            changed,
            format!("{table}/dev/sdb /data ext4 defaults,nofail 0 2\n")
        );
        assert_eq!(without_entry(&changed, "/data"), table);
        assert_eq!(find(table, "/data"), None);
        assert_eq!(find("# /dev/sdb /data ext4 defaults 0 2\n", "/data"), None);
    }

    #[test]
    fn mount_points_are_read_from_the_mount_table() {
        let mounts = "/dev/sda1 / ext4 rw 0 0\n/dev/sdb /mnt/my\\040data ext4 rw 0 0\n";
        assert!(mounted(mounts, "/mnt/my data"));
        assert!(!mounted(mounts, "/mnt"));
    }
}
