use ember_protocol::{Atom, Change, Data, Packed, Reply, Skip, Text};

use crate::bindings::ember::module::types as wit;

pub fn value(data: Data) -> Vec<wit::Atom> {
    Packed::from(data)
        .into_atoms()
        .into_iter()
        .map(|atom| match atom {
            Atom::Null => wit::Atom::Null,
            Atom::Bool(flag) => wit::Atom::Boolean(flag),
            Atom::Int(number) => wit::Atom::Integer(number),
            Atom::Float(number) => wit::Atom::Float(number),
            Atom::Str(text) => wit::Atom::Text(text),
            Atom::Bytes(bytes) => wit::Atom::Bytes(bytes),
            Atom::List(count) => wit::Atom::List(count),
            Atom::Map(count) => wit::Atom::Map(count),
            Atom::Key(key) => wit::Atom::Key(key),
        })
        .collect()
}

pub fn data(atoms: Vec<wit::Atom>) -> Result<Data, String> {
    let atoms = atoms
        .into_iter()
        .map(|atom| match atom {
            wit::Atom::Null => Atom::Null,
            wit::Atom::Boolean(flag) => Atom::Bool(flag),
            wit::Atom::Integer(number) => Atom::Int(number),
            wit::Atom::Float(number) => Atom::Float(number),
            wit::Atom::Text(text) => Atom::Str(text),
            wit::Atom::Bytes(bytes) => Atom::Bytes(bytes),
            wit::Atom::List(count) => Atom::List(count),
            wit::Atom::Map(count) => Atom::Map(count),
            wit::Atom::Key(key) => Atom::Key(key),
        })
        .collect();
    Packed::from_atoms(atoms)
        .unpack()
        .map_err(|error| format!("the module returned malformed data: {error}"))
}

fn text(parts: Vec<wit::Part>) -> Text {
    parts
        .into_iter()
        .fold(Text::new(), |text, part| match part {
            wit::Part::Plain(plain) => text.plain(plain),
            wit::Part::Name(name) => text.name(name),
            wit::Part::Path(path) => text.path(path),
            wit::Part::Detail(detail) => text.detail(detail),
        })
}

pub fn reply(outcome: wit::Outcome) -> Result<Reply, String> {
    let data = data(outcome.data)?;
    if !matches!(data, Data::Map(_)) {
        return Err("the module returned data that is not a map".to_owned());
    }
    let changes = outcome
        .changes
        .into_iter()
        .map(|change| {
            let text = text(change.text);
            match change.effect {
                wit::Effect::Add => Change::add(&change.verb, text),
                wit::Effect::Update => Change::update(&change.verb, text),
                wit::Effect::Remove => Change::remove(&change.verb, text),
            }
        })
        .collect();
    let skipped = outcome.skipped.map(|skip| match skip {
        wit::Skip::Because(reason) => Skip::Because(text(reason)),
        wit::Skip::Unknown(reason) => Skip::Unknown(text(reason)),
    });
    Ok(Reply {
        changed: outcome.changed && skipped.is_none(),
        failed: false,
        skipped,
        changes,
        data: Packed::from(data),
    })
}
