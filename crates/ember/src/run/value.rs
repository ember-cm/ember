use ember_model::{Node, Origin, Value};
use ember_protocol::Data;

pub(super) fn data_field<'a>(data: &'a Data, key: &str) -> Option<&'a Data> {
    match data {
        Data::Map(entries) => entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

pub(super) fn compact(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Int(number) => number.to_string(),
        Value::Float(number) => number.to_string(),
        Value::Str(text) => text.clone(),
        Value::List(items) => format!(
            "[{}]",
            items
                .iter()
                .map(|item| compact(&item.value))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Map(entries) => format!(
            "{{{}}}",
            entries
                .iter()
                .map(|(key, item)| format!("{key}: {}", compact(&item.value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

pub(super) fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "true or false",
        Value::Int(_) | Value::Float(_) => "a number",
        Value::Str(_) => "text",
        Value::List(_) => "a list",
        Value::Map(_) => "a map",
    }
}

pub(super) fn node(value: Value, origin: &Origin) -> Node {
    Node {
        value,
        tag: None,
        origin: origin.clone(),
    }
}

pub(super) fn boolean(flag: bool, origin: &Origin) -> Node {
    node(Value::Bool(flag), origin)
}

pub(super) fn text(content: &str, origin: &Origin) -> Node {
    node(Value::Str(content.to_owned()), origin)
}

pub(super) fn insert(target: &mut Node, key: &str, value: Node) {
    if let Value::Map(entries) = &mut target.value {
        entries.insert(key.to_owned(), value);
    }
}

pub(super) fn field<'a>(target: &'a Node, key: &str) -> Option<&'a Value> {
    match &target.value {
        Value::Map(entries) => entries.get(key).map(|node| &node.value),
        _ => None,
    }
}

pub(super) fn to_node(data: &Data, origin: &Origin) -> Node {
    let value = match data {
        Data::Null => Value::Null,
        Data::Bool(flag) => Value::Bool(*flag),
        Data::Int(number) => Value::Int(*number),
        Data::Float(number) => Value::Float(*number),
        Data::Str(content) => Value::Str(content.clone()),
        Data::Bytes(bytes) => Value::Str(String::from_utf8_lossy(bytes).into_owned()),
        Data::List(items) => Value::List(items.iter().map(|item| to_node(item, origin)).collect()),
        Data::Map(entries) => Value::Map(
            entries
                .iter()
                .map(|(key, item)| (key.clone(), to_node(item, origin)))
                .collect(),
        ),
    };
    node(value, origin)
}
