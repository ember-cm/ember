use ember_protocol::{Change, Text};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, lchown, symlink};
use std::path::{Path, PathBuf};

use ember_model::{Error, Node, Value};
use ember_protocol::Data;
use serde::{Deserialize, Serialize};

use crate::args::{fields, text};
use crate::{Outcome, Stop, map};

pub const NAME: &str = "file";
const ARGUMENTS: &[&str] = &["path", "state", "mode", "owner", "group", "src", "force"];
const MAX_LINKS: usize = 40;
const STATES: &str = "file, directory, link, touch or absent";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    #[default]
    File,
    Directory,
    Link,
    Touch,
    Absent,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub path: String,
    pub state: State,
    pub mode: Option<u32>,
    pub owner: Option<String>,
    pub group: Option<String>,
    pub src: Option<String>,
    pub force: bool,
}

pub fn from_node(node: &Node) -> Result<Args, Error> {
    if let Value::Map(entries) = &node.value {
        if let Some(dest) = entries.get("dest") {
            return Err(
                Error::new(dest.origin.clone(), "`file` has no argument `dest`")
                    .hint("name the file or link with `path`"),
            );
        }
    }
    let entries = fields(NAME, node, ARGUMENTS)?;
    let path_node = entries
        .get("path")
        .ok_or_else(|| Error::new(node.origin.clone(), "`file` needs `path`"))?;
    let path = text(path_node, "path")?;
    if !path.starts_with('/') {
        return Err(Error::new(
            path_node.origin.clone(),
            format!("`path` must be absolute, not `{path}`"),
        ));
    }
    let mut args = Args {
        path,
        ..Args::default()
    };
    if let Some(state) = entries.get("state") {
        args.state = match text(state, "state")?.as_str() {
            "file" => State::File,
            "directory" => State::Directory,
            "link" => State::Link,
            "touch" => State::Touch,
            "absent" => State::Absent,
            "hard" => {
                return Err(Error::new(
                    state.origin.clone(),
                    "hard links are not supported",
                ));
            }
            other => {
                return Err(Error::new(
                    state.origin.clone(),
                    format!("`state` cannot be `{other}`"),
                )
                .hint(format!("it is one of {STATES}")));
            }
        };
    }
    if let Some(mode) = entries.get("mode") {
        args.mode = Some(parse_mode(mode)?);
    }
    args.owner = entries
        .get("owner")
        .map(|node| id(node, "owner"))
        .transpose()?;
    args.group = entries
        .get("group")
        .map(|node| id(node, "group"))
        .transpose()?;
    args.src = entries
        .get("src")
        .map(|node| text(node, "src"))
        .transpose()?;
    if let Some(force) = entries.get("force") {
        let Value::Bool(flag) = force.value else {
            return Err(Error::new(
                force.origin.clone(),
                "`force` must be true or false",
            ));
        };
        args.force = flag;
    }
    let misplaced = |key: &str, why: &str| -> Result<(), Error> {
        match entries.get(key) {
            Some(value) => Err(Error::new(value.origin.clone(), format!("`{key}` {why}"))),
            None => Ok(()),
        }
    };
    match args.state {
        State::Link => {
            misplaced("mode", "has no effect on a link")?;
            if args.src.as_deref().is_none_or(str::is_empty) {
                return Err(Error::new(
                    node.origin.clone(),
                    "a link needs `src`, the path it points to",
                ));
            }
        }
        State::Absent => {
            for key in ["src", "force"] {
                misplaced(key, "has no effect when `state` is absent")?;
            }
        }
        State::File | State::Directory | State::Touch => {
            misplaced("src", "only applies to links")?;
            misplaced("force", "only applies to links")?;
        }
    }
    Ok(args)
}

pub(crate) fn parse_mode(node: &Node) -> Result<u32, Error> {
    let Value::Str(written) = &node.value else {
        return Err(Error::new(node.origin.clone(), "`mode` must be quoted")
            .hint("write it as text, such as '0755', so it cannot be read as a decimal number"));
    };
    let digits = written.strip_prefix("0o").unwrap_or(written);
    let parsed = (!digits.is_empty() && digits.len() <= 5)
        .then(|| u32::from_str_radix(digits, 8).ok())
        .flatten()
        .filter(|mode| *mode <= 0o7777);
    parsed.ok_or_else(|| {
        let error = Error::new(
            node.origin.clone(),
            format!("`{written}` is not an octal mode"),
        );
        if written.contains('=') || written.contains('+') {
            error.hint("symbolic modes are not supported; write it in octal, such as '0755'")
        } else {
            error.hint("write it in octal, such as '0755'")
        }
    })
}

fn id(node: &Node, path: &str) -> Result<String, Error> {
    let value = match &node.value {
        Value::Int(number) if *number >= 0 => number.to_string(),
        _ => text(node, path)?,
    };
    if value.is_empty() {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{path}` is empty"),
        ));
    }
    Ok(value)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Meta {
    pub(crate) uid: Option<u32>,
    pub(crate) gid: Option<u32>,
    pub(crate) mode: Option<u32>,
}

impl Meta {
    pub(crate) fn created() -> Self {
        Self {
            uid: fs::metadata("/proc/self")
                .ok()
                .map(|metadata| metadata.uid()),
            gid: None,
            mode: None,
        }
    }

    pub(crate) fn of(metadata: &fs::Metadata) -> Self {
        Self {
            uid: Some(metadata.uid()),
            gid: Some(metadata.gid()),
            mode: Some(metadata.mode() & 0o7777),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    Missing,
    File(Meta),
    Directory(Meta),
    Link(PathBuf, Meta),
    Other(Meta),
}

impl Found {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::File(_) => "a file",
            Self::Directory(_) => "a directory",
            Self::Link(..) => "a link",
            Self::Other(_) => "a special file",
        }
    }
}

#[derive(Debug)]
struct Entry {
    path: PathBuf,
    found: Found,
    new: bool,
}

#[derive(Debug, Default)]
pub struct Overlay {
    entries: Vec<Entry>,
}

impl Overlay {
    pub(crate) fn record(&mut self, path: &Path, found: Found, new: bool) {
        let was_new = self
            .entries
            .iter()
            .any(|entry| entry.path == path && entry.new);
        let new = new || (was_new && matches!(found, Found::Directory(_)));
        let replaces_children = new || matches!(found, Found::Missing | Found::Link(..));
        self.entries.retain(|entry| {
            entry.path != path && !(replaces_children && entry.path.starts_with(path))
        });
        self.entries.push(Entry {
            path: path.to_owned(),
            found,
            new,
        });
    }

    pub(crate) fn recorded(&self, path: &Path) -> bool {
        self.entries.iter().any(|entry| entry.path == path)
    }

    fn covers(&self, path: &Path) -> bool {
        self.closest(path).is_some()
    }

    fn closest(&self, path: &Path) -> Option<&Entry> {
        self.entries
            .iter()
            .filter(|entry| path.starts_with(&entry.path))
            .max_by_key(|entry| entry.path.components().count())
    }
}

pub(crate) fn real(path: &Path) -> Result<Found, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(Found::Missing);
        }
        Err(error) => return Err(format!("cannot read `{}`: {error}", path.display())),
    };
    let meta = Meta::of(&metadata);
    let kind = metadata.file_type();
    Ok(if kind.is_symlink() {
        let target = fs::read_link(path)
            .map_err(|error| format!("cannot read link `{}`: {error}", path.display()))?;
        Found::Link(target, meta)
    } else if kind.is_dir() {
        Found::Directory(meta)
    } else if kind.is_file() {
        Found::File(meta)
    } else {
        Found::Other(meta)
    })
}

pub(crate) fn look(path: &Path, view: Option<&Overlay>) -> Result<Found, String> {
    let mut path = path.to_owned();
    for _ in 0..MAX_LINKS {
        let Some(entry) = view.and_then(|overlay| overlay.closest(&path)) else {
            return real(&path);
        };
        if entry.path == path {
            return Ok(entry.found.clone());
        }
        let known = &entry.path;
        match &entry.found {
            Found::Link(target, _) => {
                let rest = path.strip_prefix(known).unwrap_or(&path).to_owned();
                path = known.parent().unwrap_or(known).join(target).join(rest);
            }
            Found::Directory(_) if entry.new => return Ok(Found::Missing),
            Found::Directory(_) => return real(&path),
            Found::Missing | Found::File(_) | Found::Other(_) => return Ok(Found::Missing),
        }
    }
    Err(format!("`{}` has too many levels of links", path.display()))
}

pub(crate) fn follow(path: &Path, view: Option<&Overlay>) -> Result<Found, String> {
    let mut current = path.to_owned();
    for _ in 0..MAX_LINKS {
        match look(&current, view)? {
            Found::Link(target, _) => {
                current = current.parent().unwrap_or(&current).join(target);
            }
            other => return Ok(other),
        }
    }
    Err(format!("`{}` has too many levels of links", path.display()))
}

#[derive(Debug)]
pub(crate) enum Action {
    CreateDirectory(PathBuf),
    CreateFile(PathBuf),
    Touch(PathBuf),
    Remove(PathBuf, &'static str),
    Link {
        path: PathBuf,
        target: String,
        replaces: Option<&'static str>,
    },
    Own {
        path: PathBuf,
        uid: Option<u32>,
        gid: Option<u32>,
        link: bool,
        what: String,
    },
    Mode {
        path: PathBuf,
        mode: u32,
        what: String,
    },
}

impl Action {
    pub(crate) fn describe(&self) -> Change {
        match self {
            Self::CreateDirectory(path) => Change::add(
                "create",
                Text::new().plain("directory ").path(path.display()),
            ),
            Self::CreateFile(path) => Change::add(
                "create",
                Text::new().plain("empty file ").path(path.display()),
            ),
            Self::Touch(path) => Change::update(
                "update",
                Text::new().plain("the times of ").path(path.display()),
            ),
            Self::Remove(path, what) => Change::remove(
                "remove",
                Text::new().plain(format!("{what} ")).path(path.display()),
            ),
            Self::Link {
                path,
                target,
                replaces: None,
            } => Change::add(
                "link",
                Text::new().path(path.display()).plain(" -> ").path(target),
            ),
            Self::Link {
                path,
                target,
                replaces: Some(what),
            } => Change::update(
                "replace",
                Text::new()
                    .plain(format!("{what} "))
                    .path(path.display())
                    .plain(" with a link -> ")
                    .path(target),
            ),
            Self::Own { path, what, .. } | Self::Mode { path, what, .. } => {
                Change::update("change", Text::new().path(path.display()).detail(what))
            }
        }
    }

    pub(crate) fn apply(&self) -> Result<(), String> {
        let failed = |what: &str, path: &Path, error: std::io::Error| {
            format!("cannot {what} `{}`: {error}", path.display())
        };
        match self {
            Self::CreateDirectory(path) => {
                fs::create_dir(path).map_err(|error| failed("create directory", path, error))
            }
            Self::CreateFile(path) => fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .map(drop)
                .map_err(|error| failed("create", path, error)),
            Self::Touch(path) => {
                let now = std::time::SystemTime::now();
                fs::File::options()
                    .write(true)
                    .open(path)
                    .and_then(|file| {
                        file.set_times(fs::FileTimes::new().set_accessed(now).set_modified(now))
                    })
                    .map_err(|error| failed("touch", path, error))
            }
            Self::Remove(path, what) => if *what == "directory" {
                fs::remove_dir_all(path)
            } else {
                fs::remove_file(path)
            }
            .map_err(|error| failed("remove", path, error)),
            Self::Link {
                path,
                target,
                replaces,
            } => link(path, target, *replaces),
            Self::Own {
                path,
                uid,
                gid,
                link,
                ..
            } => if *link {
                lchown(path, *uid, *gid)
            } else {
                chown(path, *uid, *gid)
            }
            .map_err(|error| failed("change the owner of", path, error)),
            Self::Mode { path, mode, .. } => {
                fs::set_permissions(path, fs::Permissions::from_mode(*mode))
                    .map_err(|error| failed("change the mode of", path, error))
            }
        }
    }
}

fn link(path: &Path, target: &str, replaces: Option<&str>) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("cannot link `{}`: {error}", path.display());
    match replaces {
        None => symlink(target, path).map_err(failed),
        Some("directory") => {
            fs::remove_dir(path).map_err(failed)?;
            symlink(target, path).map_err(failed)
        }
        Some(_) => {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let temporary = path.with_file_name(format!(".{name}.ember-{}", std::process::id()));
            let _ = fs::remove_file(&temporary);
            symlink(target, &temporary).map_err(failed)?;
            fs::rename(&temporary, path).map_err(|error| {
                let _ = fs::remove_file(&temporary);
                failed(error)
            })
        }
    }
}

pub(crate) struct Accounts {
    users: Vec<(String, u32)>,
    groups: Vec<(String, u32)>,
}

impl Accounts {
    pub(crate) fn read() -> Self {
        let parse = |file: &str| -> Vec<(String, u32)> {
            fs::read_to_string(file)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| {
                    let mut parts = line.split(':');
                    let name = parts.next()?;
                    let id = parts.nth(1)?.parse().ok()?;
                    Some((name.to_owned(), id))
                })
                .collect()
        };
        Self {
            users: parse("/etc/passwd"),
            groups: parse("/etc/group"),
        }
    }

    fn uid(&self, user: &str) -> Result<u32, String> {
        Self::id(&self.users, user).ok_or_else(|| format!("there is no user `{user}` on the host"))
    }

    fn gid(&self, group: &str) -> Result<u32, String> {
        Self::id(&self.groups, group)
            .ok_or_else(|| format!("there is no group `{group}` on the host"))
    }

    fn id(table: &[(String, u32)], wanted: &str) -> Option<u32> {
        wanted.parse().ok().or_else(|| {
            table
                .iter()
                .find(|(name, _)| name == wanted)
                .map(|(_, id)| *id)
        })
    }

    pub(crate) fn user_name(&self, uid: u32) -> String {
        Self::name(&self.users, uid)
    }

    pub(crate) fn group_name(&self, gid: u32) -> String {
        Self::name(&self.groups, gid)
    }

    fn name(table: &[(String, u32)], wanted: u32) -> String {
        table
            .iter()
            .find(|(_, id)| *id == wanted)
            .map_or_else(|| wanted.to_string(), |(name, _)| name.clone())
    }
}

pub(crate) struct Wanted {
    uid: Option<u32>,
    gid: Option<u32>,
    mode: Option<u32>,
    accounts: Accounts,
}

impl Wanted {
    fn resolve(args: &Args) -> Result<Self, String> {
        Self::from_parts(args.owner.as_deref(), args.group.as_deref(), args.mode)
    }

    pub(crate) fn from_parts(
        owner: Option<&str>,
        group: Option<&str>,
        mode: Option<u32>,
    ) -> Result<Self, String> {
        let accounts = if owner.is_some() || group.is_some() {
            Accounts::read()
        } else {
            Accounts {
                users: Vec::new(),
                groups: Vec::new(),
            }
        };
        Ok(Self {
            uid: owner.map(|owner| accounts.uid(owner)).transpose()?,
            gid: group.map(|group| accounts.gid(group)).transpose()?,
            mode,
            accounts,
        })
    }

    pub(crate) fn over(&self, meta: Meta) -> Meta {
        Meta {
            uid: self.uid.or(meta.uid),
            gid: self.gid.or(meta.gid),
            mode: self.mode.or(meta.mode),
        }
    }
}

pub(crate) fn run(args: &Args, overlay: Option<&mut Overlay>) -> Result<Outcome, Stop> {
    let path = PathBuf::from(&args.path);
    let wanted = Wanted::resolve(args)?;
    let found = look(&path, overlay.as_deref())?;
    let actions = plan(args, &path, &found, &wanted, overlay.as_deref())?;
    match overlay {
        None => {
            for action in &actions {
                action.apply()?;
            }
        }
        Some(overlay) => remember(overlay, args, &path, &found, &wanted, &actions),
    }
    let state = match args.state {
        State::File | State::Touch => "file",
        State::Directory => "directory",
        State::Link => "link",
        State::Absent => "absent",
    };
    Ok(Outcome {
        changed: !actions.is_empty(),
        failed: false,
        skipped: None,
        changes: summarize(Vec::new(), &actions),
        data: map(vec![
            ("path", Data::Str(args.path.clone())),
            ("state", Data::Str(state.to_owned())),
        ]),
    })
}

fn remember(
    overlay: &mut Overlay,
    args: &Args,
    path: &Path,
    found: &Found,
    wanted: &Wanted,
    actions: &[Action],
) {
    for action in actions {
        if let Action::CreateDirectory(dir) = action {
            overlay.record(dir, Found::Directory(wanted.over(Meta::created())), true);
        }
    }
    let after = match (args.state, found) {
        (State::Absent, _) => Some(Found::Missing),
        (State::Link, Found::Link(target, meta))
            if target.as_os_str() == args.src.as_deref().unwrap_or_default() =>
        {
            Some(Found::Link(target.clone(), wanted.over(*meta)))
        }
        (State::Link, _) => Some(Found::Link(
            PathBuf::from(args.src.as_deref().unwrap_or_default()),
            wanted.over(Meta::created()),
        )),
        (State::Directory, Found::Directory(meta)) => Some(Found::Directory(wanted.over(*meta))),
        (State::File | State::Touch, Found::File(meta) | Found::Other(meta)) => {
            Some(Found::File(wanted.over(*meta)))
        }
        (State::Touch, Found::Missing) => Some(Found::File(wanted.over(Meta::created()))),
        _ => None,
    };
    if let Some(after) = after {
        overlay.record(path, after, false);
    }
}

fn plan(
    args: &Args,
    path: &Path,
    found: &Found,
    wanted: &Wanted,
    view: Option<&Overlay>,
) -> Result<Vec<Action>, Stop> {
    let shown = path.display();
    let mut actions = Vec::new();
    match args.state {
        State::Absent => match found {
            Found::Missing => {}
            Found::Directory(_) => actions.push(Action::Remove(path.to_owned(), "directory")),
            Found::Link(..) => actions.push(Action::Remove(path.to_owned(), "link")),
            Found::File(_) | Found::Other(_) => {
                actions.push(Action::Remove(path.to_owned(), "file"));
            }
        },
        State::Directory => match found {
            Found::Directory(meta) => attributes(wanted, path, Some(*meta), false, &mut actions),
            Found::Link(..) => match follow(path, view)? {
                Found::Directory(meta) => attributes(wanted, path, Some(meta), false, &mut actions),
                other => {
                    return Err(format!(
                        "`{shown}` is a link to {}, not a directory",
                        other.name()
                    )
                    .into());
                }
            },
            Found::Missing => {
                let mut missing = vec![path.to_owned()];
                let mut parent = path.parent();
                while let Some(dir) = parent {
                    match follow(dir, view)? {
                        Found::Missing => missing.push(dir.to_owned()),
                        Found::Directory(_) => break,
                        other => {
                            return Err(format!(
                                "`{}` is {}, not a directory",
                                dir.display(),
                                other.name()
                            )
                            .into());
                        }
                    }
                    parent = dir.parent();
                }
                for dir in missing.into_iter().rev() {
                    actions.push(Action::CreateDirectory(dir.clone()));
                    attributes(wanted, &dir, Some(Meta::created()), false, &mut actions);
                }
            }
            other => return Err(format!("`{shown}` is {}, not a directory", other.name()).into()),
        },
        State::File => {
            let meta = match found {
                Found::Missing => {
                    return Err(format!(
                        "`{shown}` does not exist; use state touch to create an empty file"
                    )
                    .into());
                }
                Found::Directory(_) => return Err(format!("`{shown}` is a directory").into()),
                Found::Link(..) => match follow(path, view)? {
                    Found::File(meta) | Found::Other(meta) => meta,
                    other => return Err(format!("`{shown}` is a link to {}", other.name()).into()),
                },
                Found::File(meta) | Found::Other(meta) => *meta,
            };
            attributes(wanted, path, Some(meta), false, &mut actions);
        }
        State::Touch => {
            let meta = match found {
                Found::Missing => None,
                Found::Directory(_) => return Err(format!("`{shown}` is a directory").into()),
                Found::Link(..) => match follow(path, view)? {
                    Found::File(meta) | Found::Other(meta) => Some(meta),
                    other => return Err(format!("`{shown}` is a link to {}", other.name()).into()),
                },
                Found::File(meta) | Found::Other(meta) => Some(*meta),
            };
            if meta.is_none() {
                parent_exists(path, view)?;
                actions.push(Action::CreateFile(path.to_owned()));
                attributes(wanted, path, Some(Meta::created()), false, &mut actions);
            } else {
                actions.push(Action::Touch(path.to_owned()));
                attributes(wanted, path, meta, false, &mut actions);
            }
        }
        State::Link => {
            let target = args.src.clone().unwrap_or_default();
            parent_exists(path, view)?;
            if !args.force {
                let resolved = path.parent().unwrap_or(path).join(&target);
                if follow(&resolved, view)? == Found::Missing {
                    return Err(format!(
                        "the link target `{target}` does not exist; set `force: true` to link it anyway"
                    ).into());
                }
            }
            let replaces = match found {
                Found::Missing => None,
                Found::Link(current, meta) => {
                    if current.as_os_str() == target.as_str() {
                        attributes(wanted, path, Some(*meta), true, &mut actions);
                        return Ok(actions);
                    }
                    Some("link")
                }
                Found::Directory(_) => {
                    let empty = match fs::read_dir(path) {
                        Ok(mut entries) => entries.next().is_none(),
                        Err(error) if error.kind() == ErrorKind::NotFound => true,
                        Err(error) => return Err(format!("cannot read `{shown}`: {error}").into()),
                    };
                    if !args.force || !empty {
                        return Err(format!(
                            "`{shown}` is a directory; only an empty directory is replaced, and only with `force: true`"
                        ).into());
                    }
                    Some("directory")
                }
                other => {
                    if !args.force {
                        return Err(format!(
                            "`{shown}` is {}; set `force: true` to replace it with a link",
                            other.name()
                        )
                        .into());
                    }
                    Some("file")
                }
            };
            actions.push(Action::Link {
                path: path.to_owned(),
                target,
                replaces,
            });
            attributes(wanted, path, Some(Meta::created()), true, &mut actions);
        }
    }
    Ok(actions)
}

pub(crate) fn summarize(lead: Vec<(Option<PathBuf>, Change)>, actions: &[Action]) -> Vec<Change> {
    let mut lines = lead;
    for action in actions {
        let created = match action {
            Action::CreateDirectory(path)
            | Action::CreateFile(path)
            | Action::Link { path, .. } => Some(path.clone()),
            Action::Own { path, what, .. } | Action::Mode { path, what, .. } => {
                let made = lines
                    .iter_mut()
                    .find(|(created, _)| created.as_deref() == Some(path.as_path()));
                if let Some((_, line)) = made {
                    line.text = std::mem::take(&mut line.text).detail(what);
                    continue;
                }
                None
            }
            Action::Touch(_) | Action::Remove(..) => None,
        };
        lines.push((created, action.describe()));
    }
    lines.into_iter().map(|(_, line)| line).collect()
}

pub(crate) fn parent_exists(path: &Path, view: Option<&Overlay>) -> Result<(), Stop> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    match follow(parent, view)? {
        Found::Directory(_) => Ok(()),
        Found::Missing if view.is_some_and(|overlay| !overlay.covers(parent)) => {
            Err(Stop::Unknown(Text::new().path(parent.display()).plain(
                " does not exist yet; a package or command earlier in the run may create it",
            )))
        }
        _ => Err(Stop::Error(format!(
            "`{}` is not a directory; create it first",
            parent.display()
        ))),
    }
}

pub(crate) fn attributes(
    wanted: &Wanted,
    path: &Path,
    current: Option<Meta>,
    link: bool,
    actions: &mut Vec<Action>,
) {
    let current = current.unwrap_or_default();
    let accounts = &wanted.accounts;
    let uid = wanted.uid.filter(|uid| current.uid != Some(*uid));
    let gid = wanted.gid.filter(|gid| current.gid != Some(*gid));
    let mut parts = Vec::new();
    if let Some(uid) = uid {
        let was = current.uid.map(|was| accounts.user_name(was));
        parts.push(change("owner", was, accounts.user_name(uid)));
    }
    if let Some(gid) = gid {
        let was = current.gid.map(|was| accounts.group_name(was));
        parts.push(change("group", was, accounts.group_name(gid)));
    }
    if !parts.is_empty() {
        actions.push(Action::Own {
            path: path.to_owned(),
            uid,
            gid,
            link,
            what: parts.join(", "),
        });
    }
    if let Some(mode) = wanted.mode.filter(|mode| current.mode != Some(*mode)) {
        actions.push(Action::Mode {
            path: path.to_owned(),
            mode,
            what: change(
                "mode",
                current.mode.map(|mode| format!("{mode:04o}")),
                format!("{mode:04o}"),
            ),
        });
    }
}

pub(crate) fn change(what: &str, was: Option<String>, wanted: String) -> String {
    match was {
        Some(was) => format!("{what} {was} -> {wanted}"),
        None => format!("{what} {wanted}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Args, Overlay, State, from_node, run as run_file};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::Path;

    fn node(source: &str) -> ember_model::Node {
        ember_yaml::load(source, "tasks.yml").unwrap()
    }

    fn parse_error(source: &str) -> String {
        from_node(&node(source)).unwrap_err().to_string()
    }

    fn args(path: &Path, state: State) -> Args {
        Args {
            path: path.to_string_lossy().into_owned(),
            state,
            ..Args::default()
        }
    }

    fn run(args: &Args, check: bool) -> Result<crate::Outcome, String> {
        let overlay = &mut Overlay::default();
        run_file(args, check.then_some(overlay)).map_err(|stop| stop.to_string())
    }

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path).unwrap().mode() & 0o7777
    }

    #[test]
    fn reads_arguments() {
        let parsed = from_node(&node(
            "{path: /srv/app, state: directory, mode: '0750', owner: app, group: 0}",
        ))
        .unwrap();
        assert_eq!(parsed.state, State::Directory);
        assert_eq!(parsed.mode, Some(0o750));
        assert_eq!(parsed.owner.as_deref(), Some("app"));
        assert_eq!(parsed.group.as_deref(), Some("0"));
        assert_eq!(
            from_node(&node("{path: /x, mode: '0o644'}")).unwrap().mode,
            Some(0o644)
        );
        assert_eq!(
            from_node(&node("{path: /x, mode: '755'}")).unwrap().mode,
            Some(0o755)
        );
        let link = from_node(&node("{path: /x, state: link, src: ../y, force: true}")).unwrap();
        assert_eq!(link.src.as_deref(), Some("../y"));
        assert!(link.force);
    }

    #[test]
    fn wrong_arguments_are_explained() {
        assert!(parse_error("{path: /x, mode: 0o755}").contains("`mode` must be quoted"));
        assert!(parse_error("{path: /x, mode: '0799'}").contains("not an octal mode"));
        assert!(parse_error("{path: /x, mode: 'u=rwx'}").contains("symbolic modes"));
        assert!(parse_error("{path: /x, mode: '17777'}").contains("not an octal mode"));
        assert!(parse_error("{path: x}").contains("must be absolute"));
        assert!(parse_error("{state: directory}").contains("needs `path`"));
        assert!(
            parse_error("{dest: /x, src: /y, state: link}")
                .contains("name the file or link with `path`")
        );
        assert!(parse_error("{path: /x, state: dir}").contains("one of file, directory"));
        assert!(parse_error("{path: /x, state: link}").contains("needs `src`"));
        assert!(
            parse_error("{path: /x, state: link, src: /y, mode: '0644'}")
                .contains("no effect on a link")
        );
        assert!(
            from_node(&node(
                "{path: /x, state: absent, owner: root, mode: '0755'}"
            ))
            .is_ok()
        );
        assert!(
            parse_error("{path: /x, state: absent, src: /y}")
                .contains("no effect when `state` is absent")
        );
        assert!(parse_error("{path: /x, src: /y}").contains("only applies to links"));
        assert!(
            parse_error("{path: /x, state: link, src: /y, force: 'yes'}").contains("true or false")
        );
        assert!(parse_error("{path: /x, state: hard}").contains("hard links"));
    }

    #[test]
    fn directories_are_created_with_their_parents_once() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("a/b/c");
        let mut wanted = args(&target, State::Directory);
        wanted.mode = Some(0o750);
        let planned = run(&wanted, true).unwrap();
        assert!(planned.changed);
        assert_eq!(planned.changes.len(), 3, "{:?}", planned.changes);
        assert!(!target.exists());
        let done = run(&wanted, false).unwrap();
        assert_eq!(done.changes, planned.changes);
        assert_eq!(mode(&dir.path().join("a")), 0o750);
        assert_eq!(mode(&target), 0o750);
        let again = run(&wanted, false).unwrap();
        assert!(!again.changed, "{:?}", again.changes);
        wanted.mode = Some(0o755);
        let changed = run(&wanted, false).unwrap();
        assert_eq!(
            changed.changes,
            [format!("change {} (mode 0750 -> 0755)", target.display())]
        );
    }

    #[test]
    fn owners_resolve_by_name_and_number() {
        let dir = tempfile::tempdir().unwrap();
        let meta = std::fs::metadata(dir.path()).unwrap();
        let mut wanted = args(dir.path(), State::Directory);
        wanted.owner = Some(meta.uid().to_string());
        wanted.group = Some(meta.gid().to_string());
        assert!(!run(&wanted, false).unwrap().changed);
        wanted.owner = Some("no-such-user-ember".to_owned());
        let error = run(&wanted, true).unwrap_err().to_string();
        assert!(error.contains("no user `no-such-user-ember`"), "{error}");
    }

    #[test]
    fn absent_removes_whatever_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let tree = dir.path().join("tree");
        std::fs::create_dir_all(tree.join("deep")).unwrap();
        std::fs::write(tree.join("deep/file"), "x").unwrap();
        let wanted = args(&tree, State::Absent);
        assert!(run(&wanted, true).unwrap().changed);
        assert!(tree.exists());
        let done = run(&wanted, false).unwrap();
        assert_eq!(
            done.changes,
            [format!("remove directory {}", tree.display())]
        );
        assert!(!tree.exists());
        assert!(!run(&wanted, false).unwrap().changed);
    }

    #[test]
    fn links_are_switched_in_place() {
        let dir = tempfile::tempdir().unwrap();
        for release in ["r1", "r2"] {
            std::fs::create_dir(dir.path().join(release)).unwrap();
        }
        let current = dir.path().join("current");
        let mut wanted = args(&current, State::Link);
        wanted.src = Some("r1".to_owned());
        assert!(run(&wanted, false).unwrap().changed);
        assert!(!run(&wanted, false).unwrap().changed);
        wanted.src = Some("r2".to_owned());
        let switched = run(&wanted, false).unwrap();
        assert_eq!(
            switched.changes,
            [format!(
                "replace link {} with a link -> r2",
                current.display()
            )]
        );
        assert_eq!(std::fs::read_link(&current).unwrap(), Path::new("r2"));
        let leftovers = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(leftovers, 3);
    }

    #[test]
    fn links_never_replace_things_silently() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        std::fs::write(&path, "data").unwrap();
        let mut wanted = args(&path, State::Link);
        wanted.src = Some("/nonexistent/ember".to_owned());
        assert!(
            run(&wanted, false)
                .unwrap_err()
                .to_string()
                .contains("does not exist; set `force: true`")
        );
        wanted.src = Some(dir.path().to_string_lossy().into_owned());
        assert!(
            run(&wanted, false)
                .unwrap_err()
                .to_string()
                .contains("is a file; set `force: true`")
        );
        wanted.force = true;
        assert!(run(&wanted, false).unwrap().changed);
        let full = dir.path().join("full");
        std::fs::create_dir(&full).unwrap();
        std::fs::write(full.join("keep"), "x").unwrap();
        let mut wanted = args(&full, State::Link);
        wanted.src = Some("/".to_owned());
        wanted.force = true;
        assert!(
            run(&wanted, false)
                .unwrap_err()
                .to_string()
                .contains("only an empty directory")
        );
        assert!(full.join("keep").exists());
    }

    #[test]
    fn file_and_touch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        let mut wanted = args(&path, State::File);
        assert!(
            run(&wanted, false)
                .unwrap_err()
                .to_string()
                .contains("use state touch")
        );
        wanted.state = State::Touch;
        wanted.mode = Some(0o600);
        assert!(run(&wanted, false).unwrap().changed);
        assert_eq!(mode(&path), 0o600);
        wanted.state = State::File;
        assert!(!run(&wanted, false).unwrap().changed);
        wanted.mode = Some(0o640);
        assert!(run(&wanted, false).unwrap().changed);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
        let error = run(&args(&dir.path().join("missing/f"), State::Touch), false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("create it first"), "{error}");
    }
}

#[cfg(test)]
mod check_mode {
    use super::{Args, Overlay, State, run};
    use crate::Stop;
    use std::path::Path;

    fn args(path: &Path, state: State) -> Args {
        Args {
            path: path.to_string_lossy().into_owned(),
            state,
            ..Args::default()
        }
    }

    #[test]
    fn later_tasks_see_what_earlier_ones_would_do() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let mut overlay = Overlay::default();
        let mut release = args(&app.join("releases/r1"), State::Directory);
        release.mode = Some(0o750);
        assert!(run(&release, Some(&mut overlay)).unwrap().changed);
        let mut current = args(&app.join("current"), State::Link);
        current.src = Some("releases/r1".to_owned());
        assert!(run(&current, Some(&mut overlay)).unwrap().changed);
        let mut config = args(&app.join("current/config"), State::Directory);
        config.mode = Some(0o750);
        let planned = run(&config, Some(&mut overlay)).unwrap();
        assert_eq!(planned.changes.len(), 1, "{:?}", planned.changes);
        assert!(!run(&release, Some(&mut overlay)).unwrap().changed);
        assert!(!run(&current, Some(&mut overlay)).unwrap().changed);
        let fresh = args(&app.join("releases/r1/old"), State::File);
        let error = run(&fresh, Some(&mut overlay)).unwrap_err().to_string();
        assert!(error.contains("does not exist"), "{error}");
        let removed = args(&app, State::Absent);
        assert!(run(&removed, Some(&mut overlay)).unwrap().changed);
        let error = run(&current, Some(&mut overlay)).unwrap_err().to_string();
        assert!(error.contains("create it first"), "{error}");
        assert!(!app.exists());
    }

    #[test]
    fn a_parent_nothing_in_the_run_creates_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let mut overlay = Overlay::default();
        let inside = args(&dir.path().join("conf.d/ember.conf"), State::Touch);
        let unknown = run(&inside, Some(&mut overlay)).unwrap_err();
        assert!(matches!(unknown, Stop::Unknown(_)), "{unknown}");
        let error = run(&inside, None).unwrap_err().to_string();
        assert!(error.contains("create it first"), "{error}");
    }

    #[test]
    fn a_directory_recreated_in_check_mode_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        std::fs::create_dir(&app).unwrap();
        std::os::unix::fs::symlink("elsewhere", app.join("current")).unwrap();
        let mut overlay = Overlay::default();
        assert!(
            run(&args(&app, State::Absent), Some(&mut overlay))
                .unwrap()
                .changed
        );
        assert!(
            run(&args(&app, State::Directory), Some(&mut overlay))
                .unwrap()
                .changed
        );
        let mut current = args(&app.join("current"), State::Link);
        current.src = Some("elsewhere".to_owned());
        current.force = true;
        let planned = run(&current, Some(&mut overlay)).unwrap();
        assert_eq!(
            planned.changes,
            [format!(
                "link {} -> elsewhere",
                app.join("current").display()
            )]
        );
        assert!(app.join("current").is_symlink());
    }
}
