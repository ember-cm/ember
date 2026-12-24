use crate::bindings::ember::module::types::Atom;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    List(Vec<Value>),
    Map(Vec<(String, Value)>),
}

impl Value {
    pub fn map<K: Into<String>, V: Into<Value>>(entries: impl IntoIterator<Item = (K, V)>) -> Self {
        Self::Map(
            entries
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        )
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Map(entries) => entries
                .iter()
                .find(|(known, _)| known == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    pub(crate) fn from_atoms(atoms: &[Atom]) -> Result<Self, String> {
        let mut rest = atoms.iter();
        let value = read(&mut rest)?;
        match rest.next() {
            None => Ok(value),
            Some(_) => Err("the arguments have trailing data".to_owned()),
        }
    }

    pub(crate) fn into_atoms(self, out: &mut Vec<Atom>) {
        match self {
            Self::Null => out.push(Atom::Null),
            Self::Bool(value) => out.push(Atom::Boolean(value)),
            Self::Int(value) => out.push(Atom::Integer(value)),
            Self::Float(value) => out.push(Atom::Float(value)),
            Self::Text(value) => out.push(Atom::Text(value)),
            Self::Bytes(value) => out.push(Atom::Bytes(value)),
            Self::List(items) => {
                out.push(Atom::List(count(items.len())));
                for item in items {
                    item.into_atoms(out);
                }
            }
            Self::Map(entries) => {
                out.push(Atom::Map(count(entries.len())));
                for (key, value) in entries {
                    out.push(Atom::Key(key));
                    value.into_atoms(out);
                }
            }
        }
    }
}

fn count(length: usize) -> u32 {
    u32::try_from(length).unwrap_or(u32::MAX)
}

fn read<'a>(atoms: &mut impl Iterator<Item = &'a Atom>) -> Result<Value, String> {
    let broken = || "the arguments are broken".to_owned();
    Ok(match atoms.next().ok_or_else(broken)? {
        Atom::Null => Value::Null,
        Atom::Boolean(value) => Value::Bool(*value),
        Atom::Integer(value) => Value::Int(*value),
        Atom::Float(value) => Value::Float(*value),
        Atom::Text(value) => Value::Text(value.clone()),
        Atom::Bytes(value) => Value::Bytes(value.clone()),
        Atom::List(length) => Value::List(
            (0..*length)
                .map(|_| read(atoms))
                .collect::<Result<_, _>>()?,
        ),
        Atom::Map(length) => Value::Map(
            (0..*length)
                .map(|_| match atoms.next() {
                    Some(Atom::Key(key)) => Ok((key.clone(), read(atoms)?)),
                    _ => Err(broken()),
                })
                .collect::<Result<_, _>>()?,
        ),
        Atom::Key(_) => return Err(broken()),
    })
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i64> for Value {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl<T: Into<Value>> From<Vec<T>> for Value {
    fn from(items: Vec<T>) -> Self {
        Self::List(items.into_iter().map(Into::into).collect())
    }
}

impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Null, Into::into)
    }
}
