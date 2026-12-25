//! Modules that Ember's agent runs on hosts.

pub mod access;
pub mod accounts;
pub mod apt;
pub mod args;
pub mod block;
pub mod command;
pub mod copy;
pub mod deb822;
pub mod facts;
pub mod fetch;
pub mod file;
mod http;
pub use http::download;
pub mod ini;
pub mod inspect;
pub mod lineinfile;
pub mod mount;
pub mod pending;
pub mod process;
pub mod reboot;
pub mod sources;
pub mod substitute;
pub mod system;
pub mod systemd;
mod textfile;
pub mod unpack;
pub mod wait;
pub mod web;

use std::fmt;
use std::path::PathBuf;

use ember_model::{Error, Node, Shape};
use ember_protocol::{Change, Data, Packed, Reply, Skip, Text, from_body, to_body};

pub const AVAILABLE: &[&str] = &[
    command::NAME,
    command::SHELL,
    file::NAME,
    copy::NAME,
    copy::TEMPLATE,
    systemd::NAME,
    apt::NAME,
    inspect::STAT,
    inspect::SLURP,
    inspect::FIND,
    system::SYSCTL,
    system::TIMEZONE,
    reboot::NAME,
    fetch::NAME,
    unpack::NAME,
    accounts::USER,
    accounts::GROUP,
    accounts::AUTHORIZED_KEY,
    system::HOSTNAME,
    block::NAME,
    lineinfile::NAME,
    substitute::NAME,
    ini::NAME,
    deb822::NAME,
    wait::NAME,
    sources::NAME,
    web::NAME,
    mount::NAME,
];

pub const PLANNED: &[&str] = &[];

fn common() -> Vec<(&'static str, Shape)> {
    vec![
        ("changed", Shape::Unknown),
        ("failed", Shape::Unknown),
        ("skipped", Shape::Unknown),
        ("skip_reason", Shape::Unknown),
        ("msg", Shape::Unknown),
    ]
}

pub fn external_shape(fields: Vec<(String, Shape)>) -> Shape {
    Shape::map(common()).with(fields)
}

pub fn arguments(name: &str) -> Option<Vec<&'static str>> {
    let fixed: &[&str] = match name {
        command::NAME => command::ARGUMENTS,
        command::SHELL => command::SHELL_ARGUMENTS,
        file::NAME => file::ARGUMENTS,
        copy::NAME => copy::COPY_ARGUMENTS,
        copy::TEMPLATE => copy::TEMPLATE_ARGUMENTS,
        systemd::NAME => systemd::ARGUMENTS,
        apt::NAME => apt::ARGUMENTS,
        inspect::STAT => inspect::STAT_ARGUMENTS,
        inspect::SLURP => inspect::SLURP_ARGUMENTS,
        inspect::FIND => inspect::FIND_ARGUMENTS,
        system::SYSCTL => system::SYSCTL_ARGUMENTS,
        system::TIMEZONE => system::TIMEZONE_ARGUMENTS,
        system::HOSTNAME => system::HOSTNAME_ARGUMENTS,
        reboot::NAME => reboot::ARGUMENTS,
        fetch::NAME => fetch::ARGUMENTS,
        unpack::NAME => unpack::ARGUMENTS,
        accounts::USER => accounts::USER_ARGUMENTS,
        accounts::GROUP => accounts::GROUP_ARGUMENTS,
        accounts::AUTHORIZED_KEY => accounts::AUTHORIZED_KEY_ARGUMENTS,
        block::NAME => block::ARGUMENTS,
        lineinfile::NAME => lineinfile::ARGUMENTS,
        substitute::NAME => substitute::ARGUMENTS,
        ini::NAME => ini::ARGUMENTS,
        deb822::NAME => return Some(deb822::arguments()),
        wait::NAME => wait::ARGUMENTS,
        sources::NAME => sources::ARGUMENTS,
        web::NAME => web::ARGUMENTS,
        mount::NAME => mount::ARGUMENTS,
        _ => return None,
    };
    Some(fixed.to_vec())
}

pub fn shape(name: &str) -> Shape {
    if !AVAILABLE.contains(&name) {
        return Shape::Unknown;
    }
    let mut fields = common();
    let lines = || Shape::List(Box::new(Shape::Unknown));
    match name {
        command::NAME | command::SHELL => fields.extend([
            ("rc", Shape::Unknown),
            ("stdout", Shape::Unknown),
            ("stderr", Shape::Unknown),
            ("stdout_lines", lines()),
            ("stderr_lines", lines()),
            ("stdout_truncated", Shape::Unknown),
            ("stderr_truncated", Shape::Unknown),
        ]),
        file::NAME => fields.extend([("path", Shape::Unknown), ("state", Shape::Unknown)]),
        apt::NAME => fields.push(("cache_updated", Shape::Unknown)),
        accounts::USER => fields.extend([
            ("name", Shape::Unknown),
            ("uid", Shape::Unknown),
            ("home", Shape::Unknown),
            ("shell", Shape::Unknown),
            ("state", Shape::Unknown),
        ]),
        accounts::GROUP => fields.extend([
            ("name", Shape::Unknown),
            ("gid", Shape::Unknown),
            ("state", Shape::Unknown),
        ]),
        accounts::AUTHORIZED_KEY => {
            fields.extend([("user", Shape::Unknown), ("path", Shape::Unknown)])
        }
        system::HOSTNAME | system::SYSCTL | system::TIMEZONE => {
            fields.push(("name", Shape::Unknown));
        }
        reboot::NAME => fields.extend([("rebooted", Shape::Unknown), ("elapsed", Shape::Unknown)]),
        mount::NAME => fields.extend([("path", Shape::Unknown), ("fstab", Shape::Unknown)]),
        block::NAME | lineinfile::NAME | substitute::NAME | ini::NAME => {
            fields.push(("path", Shape::Unknown));
        }
        web::NAME => fields.extend([
            ("status", Shape::Unknown),
            ("url", Shape::Unknown),
            ("content_type", Shape::Unknown),
            ("content_length", Shape::Unknown),
            ("json", Shape::Unknown),
            ("content", Shape::Unknown),
        ]),
        sources::NAME => fields.extend([
            ("repo", Shape::Unknown),
            ("path", Shape::Unknown),
            ("state", Shape::Unknown),
            ("cache_updated", Shape::Unknown),
            ("changed_files", Shape::Unknown),
        ]),
        wait::NAME => fields.extend([
            ("elapsed", Shape::Unknown),
            ("state", Shape::Unknown),
            ("match_groups", Shape::List(Box::new(Shape::Unknown))),
            ("port", Shape::Unknown),
            ("path", Shape::Unknown),
        ]),
        deb822::NAME => fields.extend([
            ("dest", Shape::Unknown),
            ("repo", Shape::Unknown),
            ("key_filename", Shape::Unknown),
            ("state", Shape::Unknown),
        ]),
        inspect::STAT => fields.push((
            "stat",
            Shape::map([
                ("exists", Shape::Unknown),
                ("path", Shape::Unknown),
                ("isdir", Shape::Unknown),
                ("isreg", Shape::Unknown),
                ("islnk", Shape::Unknown),
                ("mode", Shape::Unknown),
                ("uid", Shape::Unknown),
                ("gid", Shape::Unknown),
                ("owner", Shape::Unknown),
                ("group", Shape::Unknown),
                ("size", Shape::Unknown),
                ("mtime", Shape::Unknown),
                ("lnk_target", Shape::Unknown),
                ("lnk_source", Shape::Unknown),
                ("checksum", Shape::Unknown),
            ]),
        )),
        fetch::NAME => fields.extend([
            ("dest", Shape::Unknown),
            ("url", Shape::Unknown),
            ("checksum", Shape::Unknown),
            ("size", Shape::Unknown),
        ]),
        unpack::NAME => fields.extend([
            ("dest", Shape::Unknown),
            ("src", Shape::Unknown),
            ("entries", Shape::Unknown),
            ("unpacked", Shape::Unknown),
        ]),
        inspect::SLURP => fields.extend([
            ("content", Shape::Unknown),
            ("encoding", Shape::Unknown),
            ("source", Shape::Unknown),
        ]),
        inspect::FIND => fields.extend([
            (
                "files",
                Shape::List(Box::new(Shape::map([
                    ("path", Shape::Unknown),
                    ("mode", Shape::Unknown),
                    ("isdir", Shape::Unknown),
                    ("isreg", Shape::Unknown),
                    ("islnk", Shape::Unknown),
                    ("size", Shape::Unknown),
                    ("mtime", Shape::Unknown),
                    ("uid", Shape::Unknown),
                    ("gid", Shape::Unknown),
                ]))),
            ),
            ("matched", Shape::Unknown),
            ("examined", Shape::Unknown),
        ]),
        systemd::NAME => fields.extend([
            ("name", Shape::Unknown),
            ("active", Shape::Unknown),
            ("enabled", Shape::Unknown),
        ]),
        copy::NAME | copy::TEMPLATE => fields.extend([
            ("dest", Shape::Unknown),
            ("checksum", Shape::Unknown),
            ("size", Shape::Unknown),
        ]),
        _ => {}
    }
    Shape::map(fields)
}

pub fn registered(name: &str, data: Data) -> Data {
    let Data::Map(mut entries) = data else {
        return data;
    };
    if command::RUNNERS.contains(&name) {
        for stream in ["stdout", "stderr"] {
            let lines = entries
                .iter()
                .find(|(key, _)| key == stream)
                .and_then(|(_, value)| match value {
                    Data::Str(text) => Some(
                        text.lines()
                            .map(|line| Data::Str(line.to_owned()))
                            .collect(),
                    ),
                    _ => None,
                });
            if let Some(lines) = lines {
                entries.push((format!("{stream}_lines"), Data::List(lines)));
            }
        }
    }
    Data::Map(entries)
}

pub fn prepare(name: &str, args: &Node) -> Result<Vec<u8>, Error> {
    let encoded = match name {
        command::NAME => to_body(&command::from_node(args)?),
        command::SHELL => to_body(&command::shell_from_node(args)?),
        file::NAME => to_body(&file::from_node(args)?),
        systemd::NAME => to_body(&systemd::from_node(args)?),
        apt::NAME => to_body(&apt::from_node(args)?),
        system::SYSCTL => to_body(&system::sysctl_args(args)?),
        fetch::NAME => to_body(&fetch::from_node(args)?),
        unpack::NAME => to_body(&unpack::from_node(args)?),
        system::TIMEZONE => to_body(&system::timezone_args(args)?),
        reboot::NAME => to_body(&reboot::from_node(args)?),
        inspect::STAT => to_body(&inspect::stat_args(args)?),
        inspect::SLURP => to_body(&inspect::slurp_args(args)?),
        inspect::FIND => to_body(&inspect::find_args(args)?),
        accounts::USER => to_body(&accounts::user_args(args)?),
        accounts::GROUP => to_body(&accounts::group_args(args)?),
        accounts::AUTHORIZED_KEY => to_body(&accounts::key_args(args)?),
        system::HOSTNAME => to_body(&system::hostname_args(args)?),
        block::NAME => to_body(&block::from_node(args)?),
        lineinfile::NAME => to_body(&lineinfile::from_node(args)?),
        substitute::NAME => to_body(&substitute::from_node(args)?),
        ini::NAME => to_body(&ini::from_node(args)?),
        deb822::NAME => to_body(&deb822::from_node(args)?),
        wait::NAME => to_body(&wait::from_node(args)?),
        sources::NAME => to_body(&sources::from_node(args)?),
        web::NAME => to_body(&web::from_node(args)?),
        mount::NAME => to_body(&mount::from_node(args)?),
        other => {
            return Err(Error::new(
                args.origin.clone(),
                format!("module `{other}` is not available"),
            ));
        }
    };
    encoded.map_err(|error| Error::new(args.origin.clone(), error.to_string()))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub changed: bool,
    pub failed: bool,
    pub skipped: Option<Skip>,
    pub changes: Vec<Change>,
    pub data: Data,
}

impl Outcome {
    pub fn skipped(reason: impl Into<Text>) -> Self {
        Self::skip(Skip::Because(reason.into()))
    }

    pub fn unknown(reason: impl Into<Text>) -> Self {
        Self::skip(Skip::Unknown(reason.into()))
    }

    fn skip(skip: Skip) -> Self {
        Self {
            changed: false,
            failed: false,
            skipped: Some(skip),
            changes: Vec::new(),
            data: Data::Map(Vec::new()),
        }
    }
}

impl From<Outcome> for Reply {
    fn from(outcome: Outcome) -> Self {
        Self {
            changed: outcome.changed,
            failed: outcome.failed,
            skipped: outcome.skipped,
            changes: outcome.changes,
            data: Packed::from(outcome.data),
        }
    }
}

#[derive(Debug)]
pub(crate) enum Stop {
    Error(String),
    Unknown(Text),
}

impl fmt::Display for Stop {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Error(message) => out.write_str(message),
            Self::Unknown(reason) => write!(out, "{reason}"),
        }
    }
}

impl From<String> for Stop {
    fn from(message: String) -> Self {
        Self::Error(message)
    }
}

fn settle(result: Result<Outcome, Stop>) -> Result<Outcome, String> {
    match result {
        Ok(outcome) => Ok(outcome),
        Err(Stop::Unknown(reason)) => Ok(Outcome::unknown(reason)),
        Err(Stop::Error(message)) => Err(message),
    }
}

#[derive(Debug, Default)]
struct Assumed {
    files: file::Overlay,
    lists: apt::Lists,
}

pub fn cache(kind: &str) -> Result<PathBuf, String> {
    std::env::var_os("XDG_CACHE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .map(|base| base.join("ember").join(kind))
        .ok_or_else(|| "there is no HOME for the Ember cache".to_owned())
}

#[derive(Debug, Default)]
pub struct Session {
    assumed: Assumed,
}

impl Session {
    pub fn run(&mut self, name: &str, args: &[u8], check: bool) -> Result<Outcome, String> {
        let assumed = check.then_some(&mut self.assumed);
        if name == apt::NAME {
            return settle(apt::run(
                &decode(args)?,
                assumed.map(|assumed| &mut assumed.lists),
            ));
        }
        run(name, args, assumed.map(|assumed| &mut assumed.files))
    }

    pub fn forget(&mut self) {
        self.assumed = Assumed::default();
    }

    pub fn take_files(&mut self) -> file::Overlay {
        std::mem::take(&mut self.assumed.files)
    }

    pub fn restore_files(&mut self, files: file::Overlay) {
        self.assumed.files = files;
    }
}

fn run(name: &str, args: &[u8], overlay: Option<&mut file::Overlay>) -> Result<Outcome, String> {
    match name {
        command::NAME | command::SHELL if overlay.is_some() => {
            Ok(Outcome::unknown("commands do not run in check mode"))
        }
        command::NAME | command::SHELL => command::run(decode(args)?),
        file::NAME => settle(file::run(&decode(args)?, overlay)),
        copy::NAME => settle(copy::run(&decode(args)?, overlay)),
        systemd::NAME => systemd::run(&decode(args)?, overlay.is_some()),
        system::SYSCTL => system::sysctl(&decode(args)?, overlay.is_some()),
        system::TIMEZONE => system::timezone(&decode(args)?, overlay.is_some()),
        reboot::NAME => reboot::run(&decode(args)?, overlay.is_some()),
        inspect::STAT => inspect::stat(&decode(args)?, overlay.as_deref()),
        fetch::NAME => settle(fetch::run(&decode(args)?, overlay)),
        unpack::NAME => unpack::run(&decode(args)?, overlay),
        inspect::SLURP => inspect::slurp(&decode(args)?, overlay.as_deref()),
        inspect::FIND => inspect::find(&decode(args)?, overlay.as_deref()),
        accounts::USER => accounts::user(&decode(args)?, overlay.is_some()),
        accounts::GROUP => accounts::group(&decode(args)?, overlay.is_some()),
        accounts::AUTHORIZED_KEY => accounts::authorized_key(&decode(args)?, overlay.is_some()),
        system::HOSTNAME => system::hostname(&decode(args)?, overlay.is_some()),
        block::NAME => settle(block::run(&decode(args)?, overlay)),
        lineinfile::NAME => settle(lineinfile::run(&decode(args)?, overlay)),
        substitute::NAME => settle(substitute::run(&decode(args)?, overlay)),
        ini::NAME => settle(ini::run(&decode(args)?, overlay)),
        mount::NAME => settle(mount::run(&decode(args)?, overlay)),
        sources::NAME => sources::run(&decode(args)?, overlay.is_some()),
        deb822::NAME => deb822::run(&decode(args)?, overlay.is_some()),
        wait::NAME => wait::run(&decode(args)?, overlay.is_some()),
        web::NAME => web::run(&decode(args)?, overlay.is_some()),
        other => Err(format!("unknown module `{other}`")),
    }
}

fn decode<T: serde::de::DeserializeOwned>(args: &[u8]) -> Result<T, String> {
    from_body(args).map_err(|error| error.to_string())
}

pub(crate) fn map(entries: Vec<(&str, Data)>) -> Data {
    Data::Map(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}
