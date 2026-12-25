use ember_model::{Map, Node, Origin, Tag, Value};

#[derive(Debug)]
pub struct Line<'a> {
    pub text: String,
    pub origin: Option<&'a Origin>,
}

pub fn document(node: &Node) -> String {
    let lines = match inline(node) {
        Some(value) => return format!("{value}\n"),
        None => block(node),
    };
    let mut out = String::new();
    for line in lines {
        out.push_str(&line.text);
        out.push('\n');
    }
    out
}

pub fn map(entries: &Map) -> Vec<Line<'_>> {
    let mut lines = Vec::new();
    for (key, node) in entries {
        entry(&mut lines, &text(key), node);
    }
    lines
}

pub fn entry<'a>(lines: &mut Vec<Line<'a>>, key: &str, node: &'a Node) {
    match inline(node) {
        Some(value) => lines.push(Line {
            text: format!("{key}: {value}"),
            origin: Some(&node.origin),
        }),
        None => {
            lines.push(Line {
                text: format!("{key}:"),
                origin: Some(&node.origin),
            });
            lines.extend(indent(block(node), "  ", "  "));
        }
    }
}

fn block(node: &Node) -> Vec<Line<'_>> {
    match &node.value {
        Value::Map(entries) => map(entries),
        Value::List(items) => {
            let mut lines = Vec::new();
            for item in items {
                let inner = match inline(item) {
                    Some(value) => vec![Line {
                        text: value,
                        origin: Some(&item.origin),
                    }],
                    None => block(item),
                };
                lines.extend(indent(inner, "- ", "  "));
            }
            lines
        }
        _ => vec![Line {
            text: inline(node).unwrap_or_default(),
            origin: Some(&node.origin),
        }],
    }
}

fn indent<'a>(lines: Vec<Line<'a>>, first: &str, rest: &str) -> Vec<Line<'a>> {
    lines
        .into_iter()
        .enumerate()
        .map(|(index, line)| Line {
            text: format!("{}{}", if index == 0 { first } else { rest }, line.text),
            origin: line.origin,
        })
        .collect()
}

fn inline(node: &Node) -> Option<String> {
    if matches!(
        node.tag,
        Some(Tag::Encrypted | Tag::Decrypted | Tag::Secret)
    ) {
        return Some("<secret>".to_owned());
    }
    match &node.value {
        Value::Null => Some("null".to_owned()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Int(number) => Some(number.to_string()),
        Value::Float(number) => Some(float(*number)),
        Value::Str(value) => Some(text(value)),
        Value::List(items) if items.is_empty() => Some("[]".to_owned()),
        Value::Map(entries) if entries.is_empty() => Some("{}".to_owned()),
        Value::List(_) | Value::Map(_) => None,
    }
}

fn float(number: f64) -> String {
    if number.is_nan() {
        ".nan".to_owned()
    } else if number.is_infinite() {
        if number > 0.0 { ".inf" } else { "-.inf" }.to_owned()
    } else {
        format!("{number:?}")
    }
}

fn text(value: &str) -> String {
    if value.chars().any(|c| c.is_control()) {
        return double_quoted(value);
    }
    if is_plain(value) {
        return value.to_owned();
    }
    format!("'{}'", value.replace('\'', "''"))
}

fn is_plain(value: &str) -> bool {
    let Some(first) = value.chars().next() else {
        return false;
    };
    if first.is_whitespace() || value.ends_with(char::is_whitespace) || value.ends_with(':') {
        return false;
    }
    if "-?:,[]{}#&*!|>'\"%@`".contains(first) {
        return false;
    }
    if value.contains(": ") || value.contains(" #") {
        return false;
    }
    matches!(
        crate::load(&format!("v: {value}"), "-").map(|node| node.value),
        Ok(Value::Map(entries)) if entries.get("v").is_some_and(|v| v.value == Value::Str(value.to_owned()))
    )
}

fn double_quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len().saturating_add(2));
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
