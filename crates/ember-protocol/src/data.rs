use serde::{Deserialize, Serialize};

use crate::Error;

pub const MAX_DEPTH: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Bytes(Vec<u8>),
    List(Vec<Data>),
    Map(Vec<(String, Data)>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Packed(Vec<Atom>);

impl Packed {
    pub fn unpack(self) -> Result<Data, Error> {
        Data::try_from(self)
    }

    pub fn from_atoms(atoms: Vec<Atom>) -> Self {
        Self(atoms)
    }

    pub fn into_atoms(self) -> Vec<Atom> {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Atom {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Bytes(Vec<u8>),
    List(u32),
    Map(u32),
    Key(String),
}

enum Pending {
    Value(Data),
    Key(String),
}

impl From<Data> for Packed {
    fn from(data: Data) -> Self {
        let mut atoms = Vec::new();
        let mut pending = vec![Pending::Value(data)];
        while let Some(next) = pending.pop() {
            let data = match next {
                Pending::Key(key) => {
                    atoms.push(Atom::Key(key));
                    continue;
                }
                Pending::Value(data) => data,
            };
            atoms.push(match data {
                Data::Null => Atom::Null,
                Data::Bool(flag) => Atom::Bool(flag),
                Data::Int(number) => Atom::Int(number),
                Data::Float(number) => Atom::Float(number),
                Data::Str(text) => Atom::Str(text),
                Data::Bytes(bytes) => Atom::Bytes(bytes),
                Data::List(items) => {
                    let count = u32::try_from(items.len()).unwrap_or(u32::MAX);
                    pending.extend(items.into_iter().rev().map(Pending::Value));
                    Atom::List(count)
                }
                Data::Map(entries) => {
                    let count = u32::try_from(entries.len()).unwrap_or(u32::MAX);
                    for (key, value) in entries.into_iter().rev() {
                        pending.push(Pending::Value(value));
                        pending.push(Pending::Key(key));
                    }
                    Atom::Map(count)
                }
            });
        }
        Self(atoms)
    }
}

enum Open {
    List(u32, Vec<Data>),
    Map(u32, Vec<(String, Data)>, Option<String>),
}

impl TryFrom<Packed> for Data {
    type Error = Error;

    fn try_from(packed: Packed) -> Result<Self, Error> {
        let mut atoms = packed.0.into_iter();
        let mut stack: Vec<Open> = Vec::new();
        loop {
            let atom = atoms
                .next()
                .ok_or_else(|| Error::new("data ends in the middle of a value"))?;
            let awaiting_key = matches!(stack.last(), Some(Open::Map(_, _, None)));
            let mut value = match atom {
                Atom::Key(key) => match stack.last_mut() {
                    Some(Open::Map(_, _, slot @ None)) => {
                        *slot = Some(key);
                        continue;
                    }
                    _ => return Err(Error::new("a map key where a value belongs")),
                },
                _ if awaiting_key => return Err(Error::new("a map value without a key")),
                Atom::List(0) => Data::List(Vec::new()),
                Atom::Map(0) => Data::Map(Vec::new()),
                Atom::List(count) | Atom::Map(count) if stack.len() >= MAX_DEPTH => {
                    let _ = count;
                    return Err(Error::new(format!(
                        "data is nested deeper than {MAX_DEPTH} levels"
                    )));
                }
                Atom::List(count) => {
                    stack.push(Open::List(count, Vec::new()));
                    continue;
                }
                Atom::Map(count) => {
                    stack.push(Open::Map(count, Vec::new(), None));
                    continue;
                }
                Atom::Null => Data::Null,
                Atom::Bool(flag) => Data::Bool(flag),
                Atom::Int(number) => Data::Int(number),
                Atom::Float(number) => Data::Float(number),
                Atom::Str(text) => Data::Str(text),
                Atom::Bytes(bytes) => Data::Bytes(bytes),
            };
            loop {
                let Some(open) = stack.last_mut() else {
                    return match atoms.next() {
                        None => Ok(value),
                        Some(_) => Err(Error::new("data continues after the value")),
                    };
                };
                let done = match open {
                    Open::List(count, items) => {
                        items.push(value);
                        items.len() == usize::try_from(*count).unwrap_or(usize::MAX)
                    }
                    Open::Map(count, entries, key) => {
                        let key = key.take().unwrap_or_default();
                        entries.push((key, value));
                        entries.len() == usize::try_from(*count).unwrap_or(usize::MAX)
                    }
                };
                if !done {
                    break;
                }
                value = match stack.pop() {
                    Some(Open::List(_, items)) => Data::List(items),
                    Some(Open::Map(_, entries, _)) => Data::Map(entries),
                    None => return Err(Error::new("data structure is inconsistent")),
                };
            }
        }
    }
}
