//! Variable layers, merge rules and value provenance.

use std::collections::{HashMap, HashSet};
use std::mem;

pub use ember_model::Error;
use ember_model::{Map, Node, Origin, Tag, Value};

pub fn merge(layers: impl IntoIterator<Item = Node>) -> Result<Map, Error> {
    let mut merger = Merger::default();
    let mut result = Map::new();
    for layer in layers {
        match layer.value {
            Value::Map(entries) => merger.merge_map(&mut result, entries, &[])?,
            Value::Null => {}
            _ => {
                return Err(Error::new(
                    layer.origin,
                    "variables must be a map of names to values",
                ));
            }
        }
    }
    Ok(result)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Segment {
    Key(String),
    Entry(String),
    Item,
}

#[derive(Default)]
struct Merger {
    declared: HashMap<Vec<Segment>, Tag>,
}

impl Merger {
    fn merge_map(&mut self, into: &mut Map, from: Map, path: &[Segment]) -> Result<(), Error> {
        for (key, node) in from {
            let child = extend(path, Segment::Key(key.clone()));
            let merged = if let Some(slot) = into.get_mut(&key) {
                let lower = mem::replace(slot, placeholder(&node.origin));
                self.merge(lower, node, &child)?
            } else {
                if let Some(node) = self.fresh(node, &child, true)? {
                    into.insert(key, node);
                }
                continue;
            };
            match merged {
                Some(node) => {
                    if let Some(slot) = into.get_mut(&key) {
                        *slot = node;
                    }
                }
                None => {
                    into.shift_remove(&key);
                }
            }
        }
        Ok(())
    }

    fn merge(
        &mut self,
        lower: Node,
        higher: Node,
        path: &[Segment],
    ) -> Result<Option<Node>, Error> {
        if higher.tag == Some(Tag::Delete) {
            return Ok(None);
        }
        let explicit = rule_of(higher.tag.as_ref());
        let rule = explicit
            .clone()
            .or_else(|| self.declared.get(path).cloned());
        let Node { value, tag, origin } = higher;
        let tag = keep(tag);
        if rule == Some(Tag::Replace) {
            return self.fresh(Node { value, tag, origin }, path, true);
        }
        let Node {
            value: below,
            origin: below_origin,
            ..
        } = lower;
        let value = match (below, value) {
            (Value::Map(mut below), Value::Map(above)) => {
                self.merge_map(&mut below, above, path)?;
                Value::Map(below)
            }
            (Value::List(below), Value::List(above)) => {
                Value::List(self.list(below, above, rule.as_ref(), path)?)
            }
            (Value::Null, Value::List(above)) => {
                Value::List(self.list(Vec::new(), above, rule.as_ref(), path)?)
            }
            (below, Value::List(_)) if explicit.is_some() => {
                let shown = explicit.map(|t| t.to_string()).unwrap_or_default();
                return Err(
                    Error::new(origin, format!("`{shown}` needs a list to extend")).hint(format!(
                        "the value below it, from {below_origin}, is {}",
                        describe(&below)
                    )),
                );
            }
            (_, value) => return self.fresh(Node { value, tag, origin }, path, true),
        };
        Ok(Some(Node { value, tag, origin }))
    }

    fn fresh(&mut self, node: Node, path: &[Segment], record: bool) -> Result<Option<Node>, Error> {
        let Node { value, tag, origin } = node;
        if tag == Some(Tag::Delete) {
            return Ok(None);
        }
        let own = rule_of(tag.as_ref());
        if let Some(rule) = own.as_ref().filter(|_| record) {
            self.declared
                .entry(path.to_vec())
                .or_insert_with(|| rule.clone());
        }
        let rule = own.or_else(|| self.declared.get(path).cloned());
        let value = match value {
            Value::Map(entries) => {
                let mut out = Map::new();
                for (key, child) in entries {
                    let child_path = extend(path, Segment::Key(key.clone()));
                    if let Some(node) = self.fresh(child, &child_path, record)? {
                        out.insert(key, node);
                    }
                }
                Value::Map(out)
            }
            Value::List(items) => Value::List(self.list(Vec::new(), items, rule.as_ref(), path)?),
            other => other,
        };
        Ok(Some(Node {
            value,
            tag: keep(tag),
            origin,
        }))
    }

    fn list(
        &mut self,
        lower: Vec<Node>,
        higher: Vec<Node>,
        rule: Option<&Tag>,
        path: &[Segment],
    ) -> Result<Vec<Node>, Error> {
        let item_path = extend(path, Segment::Item);
        match rule {
            Some(Tag::MergeBy(key)) => self.merge_by(lower, higher, key, path),
            Some(rule @ (Tag::Append | Tag::Prepend | Tag::Unique)) => {
                let mut added = Vec::new();
                let mut deleted = Vec::new();
                for item in higher {
                    if item.tag == Some(Tag::Delete) {
                        deleted.push(item.value);
                    } else if let Some(node) = self.fresh(item, &item_path, false)? {
                        added.push(node);
                    }
                }
                let mut out = if *rule == Tag::Prepend {
                    added.extend(lower);
                    added
                } else {
                    let mut out = lower;
                    out.extend(added);
                    out
                };
                out.retain(|node| !deleted.iter().any(|gone| same(gone, &node.value)));
                if *rule == Tag::Unique {
                    let mut kept: Vec<Node> = Vec::with_capacity(out.len());
                    for node in out {
                        if !kept.iter().any(|k| same(&k.value, &node.value)) {
                            kept.push(node);
                        }
                    }
                    out = kept;
                }
                Ok(out)
            }
            _ => {
                let mut out = Vec::with_capacity(higher.len());
                for item in higher {
                    if item.tag == Some(Tag::Delete) {
                        return Err(Error::new(
                            item.origin,
                            "`!delete` inside a list needs a rule on the list",
                        )
                        .hint(
                            "add !append, !prepend, !unique or !merge_by:<key> to the list, here or where it is first defined",
                        ));
                    }
                    if let Some(node) = self.fresh(item, &item_path, false)? {
                        out.push(node);
                    }
                }
                Ok(out)
            }
        }
    }

    fn merge_by(
        &mut self,
        lower: Vec<Node>,
        higher: Vec<Node>,
        key: &str,
        path: &[Segment],
    ) -> Result<Vec<Node>, Error> {
        let mut out = lower;
        let mut ids = Vec::with_capacity(out.len());
        for node in &out {
            ids.push(entry_id(node, key)?);
        }
        let mut seen = HashSet::new();
        for item in higher {
            let id = entry_id(&item, key)?;
            if !seen.insert(id.clone()) {
                return Err(Error::new(
                    item.origin,
                    format!("this list has two entries with {key} `{id}`"),
                )
                .hint(format!(
                    "entries of a list merged by `{key}` need different values for `{key}`"
                )));
            }
            let child = extend(path, Segment::Entry(id.clone()));
            let Some(index) = ids.iter().position(|existing| *existing == id) else {
                if let Some(node) = self.fresh(item, &child, true)? {
                    out.push(node);
                    ids.push(id);
                }
                continue;
            };
            let merged = match out.get_mut(index) {
                Some(slot) => {
                    let lower = mem::replace(slot, placeholder(&item.origin));
                    self.merge(lower, item, &child)?
                }
                None => continue,
            };
            match merged {
                Some(node) => {
                    if let Some(slot) = out.get_mut(index) {
                        *slot = node;
                    }
                }
                None => {
                    out.remove(index);
                    ids.remove(index);
                }
            }
        }
        Ok(out)
    }
}

fn extend(path: &[Segment], segment: Segment) -> Vec<Segment> {
    let mut out = Vec::with_capacity(path.len().saturating_add(1));
    out.extend_from_slice(path);
    out.push(segment);
    out
}

fn placeholder(origin: &Origin) -> Node {
    Node {
        value: Value::Null,
        tag: None,
        origin: origin.clone(),
    }
}

fn rule_of(tag: Option<&Tag>) -> Option<Tag> {
    match tag {
        Some(tag @ (Tag::Append | Tag::Prepend | Tag::Unique | Tag::Replace | Tag::MergeBy(_))) => {
            Some(tag.clone())
        }
        _ => None,
    }
}

fn keep(tag: Option<Tag>) -> Option<Tag> {
    tag.filter(|tag| matches!(tag, Tag::Encrypted | Tag::Decrypted | Tag::Secret))
}

fn entry_id(node: &Node, key: &str) -> Result<String, Error> {
    let id = match &node.value {
        Value::Map(entries) => entries.get(key).and_then(|value| match &value.value {
            Value::Str(text) => Some(text.clone()),
            Value::Int(number) => Some(number.to_string()),
            Value::Bool(flag) => Some(flag.to_string()),
            _ => None,
        }),
        _ => None,
    };
    id.ok_or_else(|| {
        Error::new(node.origin.clone(), format!("this entry has no `{key}`")).hint(format!(
            "every entry of a list merged by `{key}` needs a text or number `{key}`"
        ))
    })
}

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::List(x), Value::List(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(&p.value, &q.value))
        }
        (Value::Map(x), Value::Map(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| same(&v.value, &w.value)))
        }
        _ => a == b,
    }
}

fn describe(value: &Value) -> &'static str {
    match value {
        Value::Map(_) => "a map",
        Value::List(_) => "a list",
        Value::Null => "empty",
        _ => "a single value",
    }
}
