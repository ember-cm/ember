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
    pub changes: Vec<Change>,
    pub data: Packed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Effect {
    Add,
    Update,
    Remove,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub effect: Effect,
    pub text: String,
}

impl Change {
    pub fn add(text: impl Into<String>) -> Self {
        Self {
            effect: Effect::Add,
            text: text.into(),
        }
    }

    pub fn update(text: impl Into<String>) -> Self {
        Self {
            effect: Effect::Update,
            text: text.into(),
        }
    }

    pub fn remove(text: impl Into<String>) -> Self {
        Self {
            effect: Effect::Remove,
            text: text.into(),
        }
    }
}

impl std::fmt::Display for Change {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl PartialEq<str> for Change {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

impl PartialEq<&str> for Change {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}

impl PartialEq<String> for Change {
    fn eq(&self, other: &String) -> bool {
        self.text == *other
    }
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
