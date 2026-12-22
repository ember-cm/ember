use std::sync::{Arc, Weak};

use ember_model::{Node, Origin, Value};
use minijinja::value::{Enumerator, Object, ObjectRepr, Value as Jinja};

use crate::Core;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Key(String),
    Index(usize),
}

pub(crate) fn shown(path: &[Part]) -> String {
    let mut out = String::new();
    for part in path {
        match part {
            Part::Key(key) if out.is_empty() => out.push_str(key),
            Part::Key(key) => {
                out.push('.');
                out.push_str(key);
            }
            Part::Index(index) => out.push_str(&format!("[{index}]")),
        }
    }
    out
}

pub(crate) fn node_at<'n>(vars: &'n ember_model::Map, path: &[Part]) -> Option<&'n Node> {
    let (Part::Key(first), rest) = path.split_first()? else {
        return None;
    };
    let mut node = vars.get(first)?;
    for part in rest {
        node = match (part, &node.value) {
            (Part::Key(key), Value::Map(entries)) => entries.get(key)?,
            (Part::Index(index), Value::List(items)) => items.get(*index)?,
            _ => return None,
        };
    }
    Some(node)
}

#[derive(Debug)]
pub(crate) struct Lazy {
    pub(crate) core: Weak<Core>,
    pub(crate) path: Vec<Part>,
    pub(crate) marked: bool,
    pub(crate) list: bool,
}

impl Lazy {
    fn node<'c>(&self, core: &'c Core) -> Option<&'c Node> {
        node_at(&core.vars, &self.path)
    }

    fn child(&self, part: Part) -> Option<Jinja> {
        let core = self.core.upgrade()?;
        let mut path = self.path.clone();
        path.push(part);
        let node = node_at(&core.vars, &path)?;
        match core.value_at(path, node, self.marked) {
            Ok(resolved) => {
                if resolved.secret {
                    core.taint();
                }
                Some(resolved.value)
            }
            Err(error) => {
                core.fail(error);
                None
            }
        }
    }
}

impl Object for Lazy {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        if self.list {
            ObjectRepr::Seq
        } else {
            ObjectRepr::Map
        }
    }

    fn get_value(self: &Arc<Self>, key: &Jinja) -> Option<Jinja> {
        if self.list {
            let index = usize::try_from(key.clone()).ok()?;
            return self.child(Part::Index(index));
        }
        let name = key.as_str()?;
        let found = self.child(Part::Key(name.to_owned()));
        if found.is_none() {
            if let Some(core) = self.core.upgrade() {
                if let Some(Value::Map(entries)) = self.node(&core).map(|node| &node.value) {
                    if !entries.contains_key(name) {
                        let keys: Vec<String> = entries
                            .keys()
                            .take(8)
                            .map(|key| format!("`{key}`"))
                            .collect();
                        core.probe.miss(format!(
                            "`{}` has no `{name}`; it has {}",
                            shown(&self.path),
                            keys.join(", ")
                        ));
                    }
                }
            }
        }
        found
    }

    fn enumerate(self: &Arc<Self>) -> Enumerator {
        let Some(core) = self.core.upgrade() else {
            return Enumerator::Empty;
        };
        match self.node(&core).map(|node| &node.value) {
            Some(Value::List(items)) => Enumerator::Seq(items.len()),
            Some(Value::Map(entries)) => Enumerator::Values(
                entries
                    .keys()
                    .map(|key| Jinja::from(key.as_str()))
                    .collect(),
            ),
            _ => Enumerator::Empty,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Scope {
    pub(crate) core: Weak<Core>,
    pub(crate) origin: Origin,
}

impl Object for Scope {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Map
    }

    fn get_value(self: &Arc<Self>, key: &Jinja) -> Option<Jinja> {
        let core = self.core.upgrade()?;
        core.resolve_read(key.as_str()?, &self.origin)
    }

    fn enumerate(self: &Arc<Self>) -> Enumerator {
        Enumerator::NonEnumerable
    }
}
