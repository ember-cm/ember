//! Modules that Ember's agent runs on hosts.

pub mod args;
pub mod command;
pub mod file;

use ember_model::{Error, Node};
use ember_protocol::{Data, Packed, Reply, from_body, to_body};

pub const AVAILABLE: &[&str] = &[command::NAME, file::NAME];

pub const PLANNED: &[&str] = &[
    "template",
    "copy",
    "stat",
    "shell",
    "systemd",
    "apt",
    "set_fact",
    "assert",
    "debug",
    "fail",
    "meta",
    "deb822_repository",
    "apt_repository",
    "unarchive",
    "get_url",
    "slurp",
    "find",
    "blockinfile",
    "lineinfile",
    "user",
    "group",
    "sysctl",
    "mount",
    "authorized_key",
    "hostname",
    "timezone",
    "reboot",
    "uri",
];

pub fn prepare(name: &str, args: &Node) -> Result<Vec<u8>, Error> {
    let encoded = match name {
        command::NAME => to_body(&command::from_node(args)?),
        file::NAME => to_body(&file::from_node(args)?),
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
    pub skipped: Option<String>,
    pub changes: Vec<String>,
    pub data: Data,
}

impl Outcome {
    pub fn skipped(reason: impl Into<String>) -> Self {
        Self {
            changed: false,
            failed: false,
            skipped: Some(reason.into()),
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

#[derive(Debug, Default)]
pub struct Session {
    overlay: file::Overlay,
}

impl Session {
    pub fn run(&mut self, name: &str, args: &[u8], check: bool) -> Result<Outcome, String> {
        run(name, args, check.then_some(&mut self.overlay))
    }
}

fn run(name: &str, args: &[u8], overlay: Option<&mut file::Overlay>) -> Result<Outcome, String> {
    match name {
        command::NAME if overlay.is_some() => Ok(Outcome::skipped("check mode")),
        command::NAME => command::run(decode(args)?),
        file::NAME => file::run(&decode(args)?, overlay),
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
