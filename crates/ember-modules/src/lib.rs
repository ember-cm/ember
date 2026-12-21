//! Modules that Ember's agent runs on hosts.

pub mod args;
pub mod command;

use ember_model::{Error, Node};
use ember_protocol::{Data, Packed, Reply, from_body, to_body};

pub const AVAILABLE: &[&str] = &[command::NAME];

pub const PLANNED: &[&str] = &[
    "file",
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
    pub data: Data,
}

impl From<Outcome> for Reply {
    fn from(outcome: Outcome) -> Self {
        Self {
            changed: outcome.changed,
            failed: outcome.failed,
            data: Packed::from(outcome.data),
        }
    }
}

pub fn run(name: &str, args: &[u8]) -> Result<Outcome, String> {
    match name {
        command::NAME => command::run(from_body(args).map_err(|error| error.to_string())?),
        other => Err(format!("unknown module `{other}`")),
    }
}

pub(crate) fn map(entries: Vec<(&str, Data)>) -> Data {
    Data::Map(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}
