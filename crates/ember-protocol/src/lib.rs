//! Frames and messages between the controller and its agents.

mod data;
mod frame;

use std::fmt;

pub use data::{Data, MAX_DEPTH, Packed};
pub use frame::{Decoder, Frame, HEADER, Kind, MAX_BODY, encode};
use serde::{Deserialize, Serialize};

pub const PROTOCOL: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(String);

impl Error {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub version: String,
    pub build: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Module {
        name: String,
        args: Vec<u8>,
        check: bool,
    },
    Facts,
    Pending {
        project: String,
        add: Vec<Notice>,
        clear: Vec<Notice>,
    },
    Forget,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub scope: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    pub changed: bool,
    pub failed: bool,
    pub skipped: Option<String>,
    pub changes: Vec<String>,
    pub data: Packed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub message: String,
}

pub fn to_body<T: Serialize>(message: &T) -> Result<Vec<u8>, Error> {
    postcard::to_stdvec(message).map_err(|error| Error::new(format!("cannot encode: {error}")))
}

pub fn from_body<'a, T: Deserialize<'a>>(body: &'a [u8]) -> Result<T, Error> {
    let (message, rest) = postcard::take_from_bytes(body)
        .map_err(|error| Error::new(format!("malformed message: {error}")))?;
    if rest.is_empty() {
        Ok(message)
    } else {
        Err(Error::new(format!(
            "malformed message: {} bytes left over",
            rest.len()
        )))
    }
}
