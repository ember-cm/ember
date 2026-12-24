use std::fmt;

use ember_model::{Error, Map, Node, Origin, Value};
use ember_protocol::Grants;

use crate::kind::{Arg, Kind, Need, known_keys};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Capabilities {
    pub read: Vec<Pattern>,
    pub write: Vec<Pattern>,
    pub run: Vec<Vec<Pattern>>,
    pub run_while_checking: Vec<Vec<Pattern>>,
    pub api: Vec<Pattern>,
    pub connect: Vec<Pattern>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    pub pieces: Vec<Piece>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    Text(String),
    Arg(String),
}

const KEYS: &[&str] = &[
    "read",
    "write",
    "run",
    "run_while_checking",
    "api",
    "connect",
];

impl Capabilities {
    pub fn grant(&self, args: &Node) -> Result<Grants, String> {
        let empty = Map::new();
        let args = match &args.value {
            Value::Map(map) => map,
            _ => &empty,
        };
        let render = |patterns: &[Pattern]| {
            patterns
                .iter()
                .map(|pattern| pattern.render(args))
                .collect::<Result<Vec<_>, _>>()
        };
        let commands = |commands: &[Vec<Pattern>]| {
            commands
                .iter()
                .map(|words| render(words))
                .collect::<Result<Vec<_>, _>>()
        };
        Ok(Grants {
            read: render(&self.read)?,
            write: render(&self.write)?,
            run: commands(&self.run)?,
            run_while_checking: commands(&self.run_while_checking)?,
            api: render(&self.api)?,
            connect: render(&self.connect)?,
        })
    }
}

impl Capabilities {
    pub fn shown(&self) -> Vec<String> {
        let paths = |kind: &str, patterns: &[Pattern]| {
            patterns
                .iter()
                .map(|pattern| format!("{kind} {pattern}"))
                .collect::<Vec<_>>()
        };
        let commands = |kind: &str, commands: &[Vec<Pattern>]| {
            commands
                .iter()
                .map(|words| {
                    let words: Vec<String> = words.iter().map(ToString::to_string).collect();
                    format!("{kind} {}", words.join(" "))
                })
                .collect::<Vec<_>>()
        };
        [
            paths("read", &self.read),
            paths("write", &self.write),
            commands("run", &self.run),
            commands("run in check mode", &self.run_while_checking),
            paths("api", &self.api),
            paths("connect", &self.connect),
        ]
        .concat()
    }
}

impl fmt::Display for Pattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for piece in &self.pieces {
            match piece {
                Piece::Text(text) => f.write_str(text)?,
                Piece::Arg(name) => write!(f, "{{{name}}}")?,
            }
        }
        Ok(())
    }
}

impl Pattern {
    fn render(&self, args: &Map) -> Result<String, String> {
        let mut rendered = String::new();
        for piece in &self.pieces {
            match piece {
                Piece::Text(text) => rendered.push_str(text),
                Piece::Arg(name) => {
                    let value = match args.get(name).map(|node| &node.value) {
                        Some(Value::Str(text)) => text.clone(),
                        Some(Value::Int(number)) => number.to_string(),
                        _ => {
                            return Err(format!(
                                "`{name}` has no value for the module's capabilities"
                            ));
                        }
                    };
                    if value.is_empty() || value.contains('*') {
                        return Err(format!(
                            "`{name}` is `{value}`, which cannot be part of the module's capabilities"
                        ));
                    }
                    rendered.push_str(&value);
                }
            }
        }
        Ok(rendered)
    }

    fn starts_absolute(&self, args: &[(String, Arg)]) -> bool {
        match self.pieces.first() {
            Some(Piece::Text(text)) => text.starts_with('/'),
            Some(Piece::Arg(name)) => kind_of(args, name) == Some(&Kind::Path),
            None => false,
        }
    }
}

fn kind_of<'a>(args: &'a [(String, Arg)], name: &str) -> Option<&'a Kind> {
    args.iter()
        .find(|(known, _)| known == name)
        .map(|(_, arg)| &arg.kind)
}

pub fn parse(
    node: Option<&Node>,
    args: &[(String, Arg)],
    path: &str,
) -> Result<Capabilities, Error> {
    let mut out = Capabilities::default();
    let Some(node) = node else {
        return Ok(out);
    };
    let entries = match &node.value {
        Value::Null => return Ok(out),
        Value::Map(entries) => entries,
        _ => {
            return Err(Error::new(
                node.origin.clone(),
                format!("`{path}` must be a map"),
            ));
        }
    };
    known_keys(entries, path, KEYS)?;
    for (key, value) in entries {
        let shown = format!("{path}.{key}");
        let texts = texts(value, &shown)?;
        match key.as_str() {
            "run" | "run_while_checking" => {
                let commands = texts
                    .into_iter()
                    .map(|(text, origin)| command(&text, &origin, args, &shown))
                    .collect::<Result<Vec<_>, _>>()?;
                if key == "run" {
                    out.run = commands;
                } else {
                    out.run_while_checking = commands;
                }
            }
            _ => {
                let mut patterns = Vec::new();
                for (text, origin) in texts {
                    let pattern = pattern(&text, &origin, args, &shown)?;
                    match key.as_str() {
                        "connect" => address(&pattern, &text, &origin, args)?,
                        _ if !pattern.starts_absolute(args) => {
                            return Err(Error::new(
                                origin,
                                format!("`{text}` in `{shown}` must be an absolute path"),
                            )
                            .hint("start it with `/` or with an argument of type `path`"));
                        }
                        _ => {}
                    }
                    patterns.push(pattern);
                }
                match key.as_str() {
                    "read" => out.read = patterns,
                    "write" => out.write = patterns,
                    "api" => out.api = patterns,
                    _ => out.connect = patterns,
                }
            }
        }
    }
    Ok(out)
}

fn texts(node: &Node, path: &str) -> Result<Vec<(String, Origin)>, Error> {
    let Value::List(items) = &node.value else {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{path}` must be a list of text"),
        ));
    };
    items
        .iter()
        .map(|item| match &item.value {
            Value::Str(text) => Ok((text.clone(), item.origin.clone())),
            _ => Err(Error::new(
                item.origin.clone(),
                format!("`{path}` must be a list of text"),
            )),
        })
        .collect()
}

fn command(
    text: &str,
    origin: &Origin,
    args: &[(String, Arg)],
    path: &str,
) -> Result<Vec<Pattern>, Error> {
    let words = text
        .split_whitespace()
        .map(|word| pattern(word, origin, args, path))
        .collect::<Result<Vec<_>, _>>()?;
    if words.is_empty() {
        return Err(Error::new(
            origin.clone(),
            format!("`{path}` has an empty command"),
        ));
    }
    Ok(words)
}

fn pattern(
    text: &str,
    origin: &Origin,
    args: &[(String, Arg)],
    path: &str,
) -> Result<Pattern, Error> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let (before, after) = rest.split_at(open);
        if !before.is_empty() {
            pieces.push(Piece::Text(before.to_owned()));
        }
        let Some(close) = after.find('}') else {
            return Err(Error::new(
                origin.clone(),
                format!("`{text}` in `{path}` has a `{{` without `}}`"),
            ));
        };
        let name = after.get(1..close).unwrap_or_default();
        let Some((_, arg)) = args.iter().find(|(known, _)| known == name) else {
            let names: Vec<&str> = args.iter().map(|(name, _)| name.as_str()).collect();
            let error = Error::new(
                origin.clone(),
                format!("`{{{name}}}` in `{path}` is not an argument of this module"),
            );
            return Err(match ember_model::closest(name, &names) {
                Some(near) => error.hint(format!("did you mean `{near}`?")),
                None => error,
            });
        };
        if !arg.kind.is_scalar() {
            return Err(Error::new(
                origin.clone(),
                format!(
                    "`{{{name}}}` in `{path}` must be an argument of type str, int, path or enum"
                ),
            ));
        }
        if arg.need == Need::Optional {
            return Err(Error::new(
                origin.clone(),
                format!("`{{{name}}}` in `{path}` refers to an optional argument"),
            )
            .hint(format!(
                "give `{name}` a default, so the capability is always complete"
            )));
        }
        pieces.push(Piece::Arg(name.to_owned()));
        rest = after.get(close + 1..).unwrap_or_default();
    }
    if !rest.is_empty() {
        pieces.push(Piece::Text(rest.to_owned()));
    }
    Ok(Pattern { pieces })
}

fn address(
    pattern: &Pattern,
    text: &str,
    origin: &Origin,
    args: &[(String, Arg)],
) -> Result<(), Error> {
    if pattern.starts_absolute(args) {
        return Ok(());
    }
    let port = match pattern.pieces.last() {
        Some(Piece::Text(text)) => text
            .rsplit_once(':')
            .map(|(_, port)| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())),
        Some(Piece::Arg(name)) => {
            let after_colon = matches!(pattern.pieces.iter().rev().nth(1), Some(Piece::Text(text)) if text.ends_with(':'));
            Some(after_colon && kind_of(args, name) == Some(&Kind::Int))
        }
        None => None,
    };
    if port == Some(true) {
        return Ok(());
    }
    Err(Error::new(
        origin.clone(),
        format!("`{text}` in `connect` must be `host:port` or a socket path"),
    )
    .hint("a port can come from an argument of type `int`, such as `{login_host}:{login_port}`"))
}
