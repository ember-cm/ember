//! Core types shared by all Ember crates.

use std::fmt;
use std::sync::Arc;

use indexmap::IndexMap;

pub type Map = IndexMap<String, Node>;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Origin {
    pub file: Arc<str>,
    pub line: u32,
    pub column: u32,
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.column)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Tag {
    Append,
    Prepend,
    Unique,
    Replace,
    Delete,
    MergeBy(String),
    Encrypted,
    Decrypted,
    Secret,
}

impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Append => f.write_str("!append"),
            Self::Prepend => f.write_str("!prepend"),
            Self::Unique => f.write_str("!unique"),
            Self::Replace => f.write_str("!replace"),
            Self::Delete => f.write_str("!delete"),
            Self::MergeBy(key) => write!(f, "!merge_by:{key}"),
            Self::Encrypted | Self::Decrypted => f.write_str("!encrypted"),
            Self::Secret => f.write_str("!secret"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Node>),
    Map(Map),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub value: Value,
    pub tag: Option<Tag>,
    pub origin: Origin,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub origin: Origin,
    pub message: String,
    pub hint: Option<String>,
}

impl Error {
    pub fn new(origin: Origin, message: impl Into<String>) -> Self {
        Self {
            origin,
            message: message.into(),
            hint: None,
        }
    }

    #[must_use]
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.origin, self.message)?;
        if let Some(hint) = &self.hint {
            write!(f, "\n  hint: {hint}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Unknown,
    List(Box<Shape>),
    Map(Vec<(String, Shape)>),
}

impl Shape {
    pub fn map<'a>(fields: impl IntoIterator<Item = (&'a str, Shape)>) -> Self {
        Self::Map(
            fields
                .into_iter()
                .map(|(name, shape)| (name.to_owned(), shape))
                .collect(),
        )
    }

    pub fn with(self, extra: impl IntoIterator<Item = (String, Shape)>) -> Self {
        match self {
            Self::Map(mut fields) => {
                for (name, shape) in extra {
                    fields.retain(|(known, _)| *known != name);
                    fields.push((name, shape));
                }
                Self::Map(fields)
            }
            other => other,
        }
    }
}

pub fn closest<'a>(word: &str, options: &[&'a str]) -> Option<&'a str> {
    options
        .iter()
        .map(|option| (distance(word, option), *option))
        .filter(|(distance, option)| *distance <= 2.min(option.len() / 2))
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, option)| option)
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, left) in a.chars().enumerate() {
        let mut current = vec![i + 1];
        for (j, right) in b.iter().enumerate() {
            let cost = usize::from(left != *right);
            let value = (previous
                .get(j)
                .copied()
                .unwrap_or(usize::MAX)
                .saturating_add(cost))
            .min(
                previous
                    .get(j + 1)
                    .copied()
                    .unwrap_or(usize::MAX)
                    .saturating_add(1),
            )
            .min(
                current
                    .get(j)
                    .copied()
                    .unwrap_or(usize::MAX)
                    .saturating_add(1),
            );
            current.push(value);
        }
        previous = current;
    }
    previous.last().copied().unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::closest;

    #[test]
    fn suggests_near_spellings_only() {
        let options = ["chdir", "creates", "removes", "stdin"];
        assert_eq!(closest("chdri", &options), Some("chdir"));
        assert_eq!(closest("create", &options), Some("creates"));
        assert_eq!(closest("timeout", &options), None);
    }
}
