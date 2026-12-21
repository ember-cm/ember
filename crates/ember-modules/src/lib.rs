//! Modules that Ember's agent runs on hosts.

pub mod command;

use ember_protocol::{Data, Packed, Reply, from_body};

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
