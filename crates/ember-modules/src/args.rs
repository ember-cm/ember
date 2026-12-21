use ember_model::{Error, Map, Node, Tag, Value};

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
    if matches!(node.tag, Some(Tag::Secret | Tag::Encrypted)) {
        return true;
    }
    match &node.value {
        Value::List(items) => items.iter().any(secret),
        Value::Map(entries) => entries.values().any(secret),
        _ => false,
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
