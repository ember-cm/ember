use ember_model::{Error, Map, Node, Shape, Tag, Value, closest};

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Text,
    Int,
    Float,
    Bool,
    Path,
    Choice(Vec<String>),
    List(Box<Kind>),
    Dict(Box<Kind>),
    Fields(Vec<(String, Arg)>),
    Any,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Need {
    Required,
    Optional,
    Default(Node),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Arg {
    pub kind: Kind,
    pub need: Need,
    pub secret: bool,
    pub description: Option<String>,
}

const TYPES: &[&str] = &[
    "str", "int", "float", "bool", "path", "any", "enum", "list", "map",
];
const KEYS: &[&str] = &[
    "type",
    "of",
    "values",
    "fields",
    "default",
    "optional",
    "secret",
    "description",
];

impl Kind {
    pub fn is_scalar(&self) -> bool {
        matches!(self, Self::Text | Self::Int | Self::Path | Self::Choice(_))
    }

    pub fn shape(&self) -> Shape {
        match self {
            Self::List(item) => Shape::List(Box::new(item.shape())),
            Self::Fields(fields) => Shape::Map(
                fields
                    .iter()
                    .map(|(name, arg)| (name.clone(), arg.kind.shape()))
                    .collect(),
            ),
            _ => Shape::Unknown,
        }
    }

    fn simple(name: &str) -> Option<Self> {
        Some(match name {
            "str" => Self::Text,
            "int" => Self::Int,
            "float" => Self::Float,
            "bool" => Self::Bool,
            "path" => Self::Path,
            "any" => Self::Any,
            _ => return None,
        })
    }
}

pub fn spec(node: &Node, path: &str) -> Result<Arg, Error> {
    let required = |kind| Arg {
        kind,
        need: Need::Required,
        secret: false,
        description: None,
    };
    let entries = match &node.value {
        Value::Str(name) => {
            if let Some(kind) = Kind::simple(name) {
                return Ok(required(kind));
            }
            let error = Error::new(
                node.origin.clone(),
                format!("`{path}` has unknown type `{name}`"),
            );
            return Err(match name.as_str() {
                "list" | "map" | "enum" => error.hint(format!(
                    "`{name}` needs the long form, such as `{{type: {name}, {}}}`",
                    example(name)
                )),
                _ => match closest(name, TYPES) {
                    Some(near) => error.hint(format!("did you mean `{near}`?")),
                    None => error.hint(format!("types are {}", TYPES.join(", "))),
                },
            });
        }
        Value::Map(entries) => entries,
        _ => {
            return Err(Error::new(
                node.origin.clone(),
                format!("`{path}` must be a type such as `str`, or a map with `type`"),
            ));
        }
    };
    known_keys(entries, path, KEYS)?;
    let Some(type_node) = entries.get("type") else {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{path}` needs a `type`"),
        ));
    };
    let name = match &type_node.value {
        Value::Str(name) => name.as_str(),
        _ => {
            return Err(Error::new(
                type_node.origin.clone(),
                format!("`{path}.type` must be text"),
            ));
        }
    };
    let allowed: &[&str] = match name {
        "list" => &["of"],
        "map" => &["of", "fields"],
        "enum" => &["values"],
        _ => &[],
    };
    for key in ["of", "values", "fields"] {
        if let Some(found) = entries.get(key)
            && !allowed.contains(&key)
        {
            return Err(Error::new(
                found.origin.clone(),
                format!("`{key}` does not apply to type `{name}`"),
            ));
        }
    }
    let kind = match name {
        "list" => {
            let of = entries.get("of").ok_or_else(|| {
                Error::new(
                    node.origin.clone(),
                    format!("`{path}` needs `of`, the type of its items"),
                )
            })?;
            Kind::List(Box::new(item(of, &format!("{path}.of"))?))
        }
        "map" => match (entries.get("of"), entries.get("fields")) {
            (Some(of), None) => Kind::Dict(Box::new(item(of, &format!("{path}.of"))?)),
            (None, Some(fields)) => Kind::Fields(args(fields, &format!("{path}.fields"))?),
            (Some(of), Some(_)) => {
                return Err(Error::new(
                    of.origin.clone(),
                    format!("`{path}` has both `of` and `fields`"),
                )
                .hint("use `of` for any keys with one type, `fields` for known keys"));
            }
            (None, None) => {
                return Err(Error::new(
                    node.origin.clone(),
                    format!("`{path}` needs `of` or `fields`"),
                ));
            }
        },
        "enum" => {
            let values = entries.get("values").ok_or_else(|| {
                Error::new(node.origin.clone(), format!("`{path}` needs `values`"))
            })?;
            Kind::Choice(choices(values, path)?)
        }
        other => match Kind::simple(other) {
            Some(kind) => kind,
            None => {
                let error = Error::new(
                    type_node.origin.clone(),
                    format!("`{path}` has unknown type `{other}`"),
                );
                return Err(match closest(other, TYPES) {
                    Some(near) => error.hint(format!("did you mean `{near}`?")),
                    None => error.hint(format!("types are {}", TYPES.join(", "))),
                });
            }
        },
    };
    let secret = match entries.get("secret") {
        None => false,
        Some(Node {
            value: Value::Bool(flag),
            ..
        }) => *flag,
        Some(other) => {
            return Err(Error::new(
                other.origin.clone(),
                format!("`{path}.secret` must be true or false"),
            ));
        }
    };
    let need = match (entries.get("default"), entries.get("optional")) {
        (Some(default), None) => Need::Default(check(&kind, default, &format!("{path}.default"))?),
        (Some(_), Some(optional)) => {
            return Err(Error::new(
                optional.origin.clone(),
                format!("`{path}` has a `default`, so it is optional already"),
            ));
        }
        (
            None,
            Some(Node {
                value: Value::Bool(true),
                ..
            }),
        ) => Need::Optional,
        (
            None,
            Some(Node {
                value: Value::Bool(false),
                ..
            })
            | None,
        ) => Need::Required,
        (None, Some(other)) => {
            return Err(Error::new(
                other.origin.clone(),
                format!("`{path}.optional` must be true or false"),
            ));
        }
    };
    let description = entries
        .get("description")
        .map(|found| description(found, path))
        .transpose()?;
    Ok(Arg {
        kind,
        need,
        secret,
        description,
    })
}

pub fn description(node: &Node, path: &str) -> Result<String, Error> {
    match &node.value {
        Value::Str(text) if !text.trim().is_empty() => Ok(text.trim().to_owned()),
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{path}.description` must be text"),
        )),
    }
}

pub fn item(node: &Node, path: &str) -> Result<Kind, Error> {
    let arg = spec(node, path)?;
    if arg.need != Need::Required || arg.secret {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{path}` describes a value inside another one and takes only a type"),
        )
        .hint("`default`, `optional` and `secret` belong to the outer argument"));
    }
    Ok(arg.kind)
}

pub fn args(node: &Node, path: &str) -> Result<Vec<(String, Arg)>, Error> {
    match &node.value {
        Value::Null => Ok(Vec::new()),
        Value::Map(entries) => entries
            .iter()
            .map(|(name, value)| {
                crate::ident(name, &value.origin, "an argument")?;
                Ok((name.clone(), spec(value, &format!("{path}.{name}"))?))
            })
            .collect(),
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{path}` must be a map of names to types"),
        )),
    }
}

fn choices(node: &Node, path: &str) -> Result<Vec<String>, Error> {
    let Value::List(items) = &node.value else {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{path}.values` must be a list of text"),
        ));
    };
    let mut out: Vec<String> = Vec::new();
    for item in items {
        let Value::Str(text) = &item.value else {
            return Err(Error::new(
                item.origin.clone(),
                format!("`{path}.values` must be a list of text"),
            )
            .hint("quote values such as `yes` or `1`"));
        };
        if out.contains(text) {
            return Err(Error::new(
                item.origin.clone(),
                format!("`{text}` is listed twice"),
            ));
        }
        out.push(text.clone());
    }
    if out.is_empty() {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{path}.values` must not be empty"),
        ));
    }
    Ok(out)
}

fn example(name: &str) -> &'static str {
    match name {
        "list" => "of: str",
        "map" => "of: str",
        _ => "values: [present, absent]",
    }
}

pub fn known_keys(entries: &Map, path: &str, allowed: &[&str]) -> Result<(), Error> {
    for (key, value) in entries {
        if !allowed.contains(&key.as_str()) {
            let error = Error::new(
                value.origin.clone(),
                format!("`{path}` has no setting `{key}`"),
            );
            return Err(match closest(key, allowed) {
                Some(near) => error.hint(format!("did you mean `{near}`?")),
                None => error.hint(format!("its settings are {}", allowed.join(", "))),
            });
        }
    }
    Ok(())
}

pub fn check_args(
    declared: &[(String, Arg)],
    node: &Node,
    path: &str,
    what: &str,
) -> Result<Node, Error> {
    let empty = Map::new();
    let entries = match &node.value {
        Value::Map(entries) => entries,
        Value::Null => &empty,
        _ => {
            return Err(Error::new(
                node.origin.clone(),
                format!("`{path}` needs a map of {what}s"),
            ));
        }
    };
    let names: Vec<&str> = declared.iter().map(|(name, _)| name.as_str()).collect();
    for (key, value) in entries {
        if !names.contains(&key.as_str()) {
            let error = Error::new(
                value.origin.clone(),
                format!("`{path}` has no {what} `{key}`"),
            );
            return Err(match closest(key, &names) {
                Some(near) => error.hint(format!("did you mean `{near}`?")),
                None if names.is_empty() => error.hint(format!("it takes no {what}s")),
                None => error.hint(format!("its {what}s are {}", names.join(", "))),
            });
        }
    }
    let mut out = Map::new();
    for (name, arg) in declared {
        let given = entries.get(name).filter(|value| value.value != Value::Null);
        let value = match (given, &arg.need) {
            (Some(value), _) => check(&arg.kind, value, &shown(path, what, name))?,
            (None, Need::Default(default)) => default.clone(),
            (None, Need::Optional) => continue,
            (None, Need::Required) => {
                return Err(Error::new(
                    node.origin.clone(),
                    format!("`{path}` needs `{name}`"),
                ));
            }
        };
        let value = if arg.secret && value.tag.is_none() {
            Node {
                tag: Some(Tag::Secret),
                ..value
            }
        } else {
            value
        };
        out.insert(name.clone(), value);
    }
    Ok(Node {
        value: Value::Map(out),
        tag: node.tag.clone(),
        origin: node.origin.clone(),
    })
}

fn shown(path: &str, what: &str, name: &str) -> String {
    if what == "argument" {
        name.to_owned()
    } else {
        format!("{path}.{name}")
    }
}

pub fn check(kind: &Kind, node: &Node, path: &str) -> Result<Node, Error> {
    let fail = |message: String| Error::new(node.origin.clone(), message);
    match (kind, &node.value) {
        (Kind::Any, _)
        | (Kind::Text, Value::Str(_))
        | (Kind::Int, Value::Int(_))
        | (Kind::Float, Value::Int(_) | Value::Float(_))
        | (Kind::Bool, Value::Bool(_)) => Ok(node.clone()),
        (Kind::Text, Value::Int(_) | Value::Float(_) | Value::Bool(_)) => {
            Err(fail(format!("`{path}` must be text")).hint("quote it if it is meant as text"))
        }
        (Kind::Text, _) => Err(fail(format!("`{path}` must be text"))),
        (Kind::Int, Value::Str(text)) if text.trim().parse::<i64>().is_ok() => {
            Err(fail(format!("`{path}` must be a whole number")).hint("remove the quotes"))
        }
        (Kind::Int, _) => Err(fail(format!("`{path}` must be a whole number"))),
        (Kind::Float, _) => Err(fail(format!("`{path}` must be a number"))),
        (Kind::Bool, Value::Str(text))
            if ["true", "false", "yes", "no"].contains(&text.to_lowercase().as_str()) =>
        {
            Err(fail(format!("`{path}` must be true or false"))
                .hint("write true or false without quotes"))
        }
        (Kind::Bool, _) => Err(fail(format!("`{path}` must be true or false"))),
        (Kind::Path, Value::Str(text)) if text.starts_with('/') => Ok(node.clone()),
        (Kind::Path, _) => Err(fail(format!("`{path}` must be an absolute path"))),
        (Kind::Choice(values), Value::Str(text)) if values.contains(text) => Ok(node.clone()),
        (Kind::Choice(values), value) => {
            let error = fail(format!("`{path}` must be one of {}", values.join(", ")));
            let options: Vec<&str> = values.iter().map(String::as_str).collect();
            Err(match value {
                Value::Str(text) => match closest(text, &options) {
                    Some(near) => error.hint(format!("did you mean `{near}`?")),
                    None => error,
                },
                Value::Bool(_) | Value::Int(_) => error.hint("quote it"),
                _ => error,
            })
        }
        (Kind::List(item), Value::List(items)) => {
            let checked = items
                .iter()
                .enumerate()
                .map(|(index, value)| check(item, value, &format!("{path}[{index}]")))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Node {
                value: Value::List(checked),
                ..node.clone()
            })
        }
        (Kind::List(_), _) => Err(fail(format!("`{path}` must be a list"))),
        (Kind::Dict(item), Value::Map(entries)) => {
            let mut checked = Map::new();
            for (key, value) in entries {
                checked.insert(key.clone(), check(item, value, &format!("{path}.{key}"))?);
            }
            Ok(Node {
                value: Value::Map(checked),
                ..node.clone()
            })
        }
        (Kind::Fields(fields), Value::Map(_)) => check_args(fields, node, path, "field"),
        (Kind::Dict(_) | Kind::Fields(_), _) => Err(fail(format!("`{path}` must be a map"))),
    }
}
