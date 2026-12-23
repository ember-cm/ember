use ember_model::{Node, Origin, Value};
use ember_protocol::Data;

pub fn to_node(data: &Data, origin: &Origin) -> Node {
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
    Node {
        value,
        tag: None,
        origin: origin.clone(),
    }
}

pub fn to_data(node: &Node) -> Data {
    match &node.value {
        Value::Null => Data::Null,
        Value::Bool(flag) => Data::Bool(*flag),
        Value::Int(number) => Data::Int(*number),
        Value::Float(number) => Data::Float(*number),
        Value::Str(text) => Data::Str(text.clone()),
        Value::List(items) => Data::List(items.iter().map(to_data).collect()),
        Value::Map(entries) => Data::Map(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), to_data(value)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{to_data, to_node};

    #[test]
    fn values_survive_the_round_trip() {
        let node = ember_yaml::load("{a: [1, 2.5, true, null], b: {c: text}}", "x.yml").unwrap();
        let back = to_node(&to_data(&node), &node.origin);
        assert_eq!(to_data(&back), to_data(&node));
    }
}
