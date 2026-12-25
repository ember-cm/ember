use ember_model::{Error, Map, Node, Tag, Value, closest};

pub fn fields<'a>(module: &str, node: &'a Node, allowed: &[&str]) -> Result<&'a Map, Error> {
    let Value::Map(entries) = &node.value else {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{module}` needs a map of arguments"),
        ));
    };
    for (key, value) in entries {
        if !allowed.contains(&key.as_str()) {
            let error = Error::new(
                value.origin.clone(),
                format!("`{module}` has no argument `{key}`"),
            );
            return Err(match closest(key, allowed) {
                Some(near) => error.hint(format!("did you mean `{near}`?")),
                None => error.hint(format!("its arguments are {}", allowed.join(", "))),
            });
        }
    }
    Ok(entries)
}

pub fn text(node: &Node, path: &str) -> Result<String, Error> {
    match &node.value {
        Value::Str(text) => Ok(text.clone()),
        Value::Int(_) | Value::Float(_) | Value::Bool(_) => Err(Error::new(
            node.origin.clone(),
            format!("`{path}` must be text"),
        )
        .hint("quote it if it is meant as text")),
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{path}` must be text"),
        )),
    }
}

pub fn texts(node: &Node, path: &str) -> Result<Vec<String>, Error> {
    let Value::List(items) = &node.value else {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{path}` must be a list of text"),
        ));
    };
    items
        .iter()
        .map(|item| match &item.value {
            Value::Int(number) => Ok(number.to_string()),
            _ => text(item, path),
        })
        .collect()
}

pub fn secret(node: &Node) -> bool {
    if matches!(
        node.tag,
        Some(Tag::Secret | Tag::Encrypted | Tag::Decrypted)
    ) {
        return true;
    }
    match &node.value {
        Value::List(items) => items.iter().any(secret),
        Value::Map(entries) => entries.values().any(secret),
        _ => false,
    }
}

pub fn refuse(module: &str, node: &Node, hints: &[(&str, &str)]) -> Result<(), Error> {
    if let Value::Map(entries) = &node.value {
        for (key, hint) in hints {
            if let Some(value) = entries.get(*key) {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("`{module}` has no argument `{key}`"),
                )
                .hint(*hint));
            }
        }
    }
    Ok(())
}
