//! Frames and messages between the controller and its agents.

mod data;
mod frame;

use std::fmt;

pub use data::{Atom, Data, MAX_DEPTH, Packed};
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
        timeout: Option<u32>,
    },
    Facts,
    Pending {
        project: String,
        add: Vec<Notice>,
        clear: Vec<Notice>,
    },
    Forget,
    External {
        code: String,
        module: String,
        args: Vec<u8>,
        check: bool,
        grants: Grants,
        timeout: Option<u32>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grants {
    pub read: Vec<String>,
    pub write: Vec<String>,
    pub run: Vec<Vec<String>>,
    pub run_while_checking: Vec<Vec<String>>,
    pub api: Vec<String>,
    pub connect: Vec<String>,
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
    pub skipped: Option<Skip>,
    pub changes: Vec<Change>,
    pub data: Packed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Text {
    parts: Vec<Part>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Part {
    Plain(String),
    Name(String),
    Path(String),
    Detail(String),
}

impl Text {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn plain(mut self, text: impl fmt::Display) -> Self {
        let text = text.to_string();
        match self.parts.last_mut() {
            Some(Part::Plain(last)) => last.push_str(&text),
            _ => self.parts.push(Part::Plain(text)),
        }
        self
    }

    #[must_use]
    pub fn name(mut self, name: impl fmt::Display) -> Self {
        self.parts.push(Part::Name(name.to_string()));
        self
    }

    #[must_use]
    pub fn names<T: fmt::Display>(mut self, names: impl IntoIterator<Item = T>) -> Self {
        for (index, name) in names.into_iter().enumerate() {
            if index > 0 {
                self = self.plain(", ");
            }
            self = self.name(name);
        }
        self
    }

    #[must_use]
    pub fn path(mut self, path: impl fmt::Display) -> Self {
        self.parts.push(Part::Path(path.to_string()));
        self
    }

    #[must_use]
    pub fn detail(mut self, detail: impl fmt::Display) -> Self {
        let detail = detail.to_string();
        match self.parts.last_mut() {
            Some(Part::Detail(last)) => {
                last.push_str(", ");
                last.push_str(&detail);
            }
            _ => self.parts.push(Part::Detail(detail)),
        }
        self
    }

    #[must_use]
    pub fn then(mut self, other: Self) -> Self {
        for part in other.parts {
            self = match part {
                Part::Plain(text) => self.plain(text),
                Part::Detail(detail) => self.detail(detail),
                part => {
                    self.parts.push(part);
                    self
                }
            };
        }
        self
    }

    pub fn parts(&self) -> &[Part] {
        &self.parts
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Self::new().plain(text)
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self::new().plain(text)
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for part in &self.parts {
            match part {
                Part::Plain(text) | Part::Path(text) => f.write_str(text)?,
                Part::Name(name) => write!(f, "`{name}`")?,
                Part::Detail(detail) => write!(f, " ({detail})")?,
            }
        }
        Ok(())
    }
}

impl PartialEq<&str> for Text {
    fn eq(&self, other: &&str) -> bool {
        let shown = self.to_string();
        shown == *other
    }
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
    pub verb: String,
    pub text: Text,
}

impl Change {
    pub fn add(verb: &str, text: impl Into<Text>) -> Self {
        Self::new(Effect::Add, verb, text.into())
    }

    pub fn update(verb: &str, text: impl Into<Text>) -> Self {
        Self::new(Effect::Update, verb, text.into())
    }

    pub fn remove(verb: &str, text: impl Into<Text>) -> Self {
        Self::new(Effect::Remove, verb, text.into())
    }

    fn new(effect: Effect, verb: &str, text: Text) -> Self {
        Self {
            effect,
            verb: verb.to_owned(),
            text,
        }
    }
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.verb)?;
        if !self.text.is_empty() {
            write!(f, " {}", self.text)?;
        }
        Ok(())
    }
}

impl PartialEq<&str> for Change {
    fn eq(&self, other: &&str) -> bool {
        let shown = self.to_string();
        shown == *other
    }
}

impl PartialEq<String> for Change {
    fn eq(&self, other: &String) -> bool {
        let shown = self.to_string();
        shown == *other
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Skip {
    Because(Text),
    Unknown(Text),
}

impl Skip {
    pub fn reason(&self) -> &Text {
        match self {
            Self::Because(reason) | Self::Unknown(reason) => reason,
        }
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
