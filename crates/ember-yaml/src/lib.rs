//! Strict YAML loading into Ember values with tags and positions.

mod scalar;
mod tag;

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use ember_model::{Map, Node, Origin, Value};
use saphyr_parser::{Event, Marker, Parser, ScalarStyle, Span, StrInput};

pub const MAX_DEPTH: usize = 128;
pub const MAX_ALIAS_NODES: usize = 100_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub origin: Origin,
    pub message: String,
    pub hint: Option<String>,
}

impl Error {
    fn new(origin: Origin, message: impl Into<String>) -> Self {
        Self {
            origin,
            message: message.into(),
            hint: None,
        }
    }

    fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.origin, self.message)?;
        if let Some(hint) = &self.hint {
            write!(f, "\n  hint: {hint}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

pub fn load(source: &str, file: &str) -> Result<Node, Error> {
    Loader {
        parser: Parser::new_from_str(source),
        file: Arc::from(file),
        anchors: HashMap::new(),
        alias_nodes: 0,
        last: Marker::new(0, 1, 0),
    }
    .document()
}

struct Built {
    node: Node,
    size: usize,
    height: usize,
}

struct Loader<'a> {
    parser: Parser<'a, StrInput<'a>>,
    file: Arc<str>,
    anchors: HashMap<usize, Built>,
    alias_nodes: usize,
    last: Marker,
}

impl<'a> Loader<'a> {
    fn origin(&self, marker: &Marker) -> Origin {
        Origin {
            file: Arc::clone(&self.file),
            line: u32::try_from(marker.line()).unwrap_or(u32::MAX),
            column: u32::try_from(marker.col().saturating_add(1)).unwrap_or(u32::MAX),
        }
    }

    fn next(&mut self) -> Result<(Event<'a>, Span), Error> {
        match self.parser.next() {
            Some(Ok((event, span))) => {
                self.last = span.end;
                Ok((event, span))
            }
            Some(Err(error)) => Err(Error::new(self.origin(error.marker()), error.info())),
            None => Err(Error::new(
                self.origin(&self.last),
                "unexpected end of input",
            )),
        }
    }

    fn document(mut self) -> Result<Node, Error> {
        let (event, span) = self.next()?;
        if !matches!(event, Event::StreamStart) {
            return Err(Error::new(
                self.origin(&span.start),
                "expected a YAML stream",
            ));
        }
        let (event, span) = self.next()?;
        match event {
            Event::StreamEnd => {
                return Ok(Node {
                    value: Value::Null,
                    tag: None,
                    origin: self.origin(&Marker::new(0, 1, 0)),
                });
            }
            Event::DocumentStart(_) => {}
            _ => return Err(Error::new(self.origin(&span.start), "expected a document")),
        }
        let (event, span) = self.next()?;
        let built = self.node(event, span, 1)?;
        let (event, span) = self.next()?;
        if !matches!(event, Event::DocumentEnd) {
            return Err(Error::new(
                self.origin(&span.start),
                "expected the end of the document",
            ));
        }
        let (event, span) = self.next()?;
        match event {
            Event::StreamEnd => Ok(built.node),
            _ => Err(Error::new(
                self.origin(&span.start),
                "a file must contain one YAML document",
            )
            .hint("split the documents into separate files")),
        }
    }

    fn node(&mut self, event: Event<'a>, span: Span, depth: usize) -> Result<Built, Error> {
        let origin = self.origin(&span.start);
        if depth > MAX_DEPTH {
            return Err(Error::new(
                origin,
                format!("values are nested deeper than {MAX_DEPTH} levels"),
            ));
        }
        match event {
            Event::Scalar(text, style, anchor, tag) => {
                let tag = tag::parse(tag.as_deref(), tag::Kind::Scalar, &origin)?;
                let value = if tag == Some(ember_model::Tag::Encrypted) {
                    Value::Str(text.into_owned())
                } else {
                    scalar::resolve(&text, style, &origin)?
                };
                self.finish(anchor, Node { value, tag, origin }, 1, 1)
            }
            Event::SequenceStart(anchor, tag) => {
                let tag = tag::parse(tag.as_deref(), tag::Kind::List, &origin)?;
                let mut items = Vec::new();
                let mut size = 1usize;
                let mut height = 1usize;
                loop {
                    let (event, span) = self.next()?;
                    if matches!(event, Event::SequenceEnd) {
                        break;
                    }
                    let item = self.node(event, span, depth.saturating_add(1))?;
                    size = size.saturating_add(item.size);
                    height = height.max(item.height.saturating_add(1));
                    items.push(item.node);
                }
                let node = Node {
                    value: Value::List(items),
                    tag,
                    origin,
                };
                self.finish(anchor, node, size, height)
            }
            Event::MappingStart(anchor, tag) => {
                let tag = tag::parse(tag.as_deref(), tag::Kind::Map, &origin)?;
                let (map, size, height) = self.mapping(depth)?;
                let node = Node {
                    value: Value::Map(map),
                    tag,
                    origin,
                };
                self.finish(anchor, node, size, height)
            }
            Event::Alias(id) => self.alias(id, origin, depth),
            _ => Err(Error::new(origin, "unexpected YAML structure")),
        }
    }

    fn finish(
        &mut self,
        anchor: usize,
        node: Node,
        size: usize,
        height: usize,
    ) -> Result<Built, Error> {
        if anchor != 0 {
            self.anchors.insert(
                anchor,
                Built {
                    node: node.clone(),
                    size,
                    height,
                },
            );
        }
        Ok(Built { node, size, height })
    }

    fn alias(&mut self, id: usize, origin: Origin, depth: usize) -> Result<Built, Error> {
        let Some(anchor) = self.anchors.get(&id) else {
            return Err(Error::new(origin, "alias refers to an unknown anchor"));
        };
        if depth.saturating_add(anchor.height).saturating_sub(1) > MAX_DEPTH {
            return Err(Error::new(
                origin,
                format!("values are nested deeper than {MAX_DEPTH} levels"),
            ));
        }
        self.alias_nodes = self.alias_nodes.saturating_add(anchor.size);
        if self.alias_nodes > MAX_ALIAS_NODES {
            return Err(Error::new(
                origin,
                format!("aliases expand to more than {MAX_ALIAS_NODES} values"),
            )
            .hint("this limit protects against files that expand without bound"));
        }
        Ok(Built {
            node: anchor.node.clone(),
            size: anchor.size,
            height: anchor.height,
        })
    }

    fn mapping(&mut self, depth: usize) -> Result<(Map, usize, usize), Error> {
        let mut map = Map::new();
        let mut key_origins: Vec<Origin> = Vec::new();
        let mut merges: Vec<Node> = Vec::new();
        let mut size = 1usize;
        let mut height = 1usize;
        loop {
            let (event, span) = self.next()?;
            let key_origin = self.origin(&span.start);
            let (key, style) = match event {
                Event::MappingEnd => break,
                Event::Scalar(text, style, anchor, tag) => {
                    if tag.is_some() {
                        return Err(Error::new(key_origin, "keys cannot have tags"));
                    }
                    if anchor != 0 {
                        return Err(Error::new(key_origin, "keys cannot have anchors"));
                    }
                    (text, style)
                }
                Event::Alias(_) => {
                    return Err(Error::new(key_origin, "aliases cannot be used as keys"));
                }
                _ => {
                    return Err(Error::new(
                        key_origin,
                        "keys must be text, not lists or maps",
                    ));
                }
            };
            let (event, span) = self.next()?;
            let value = self.node(event, span, depth.saturating_add(1))?;
            size = size.saturating_add(value.size);
            height = height.max(value.height.saturating_add(1));
            if style == ScalarStyle::Plain {
                if key == "<<" {
                    merges.push(value.node);
                    continue;
                }
                scalar::check_key(&key, &key_origin)?;
            }
            if let Some(first) = map
                .get_index_of(key.as_ref())
                .and_then(|index| key_origins.get(index))
            {
                return Err(Error::new(key_origin, format!("duplicate key `{key}`"))
                    .hint(format!("it is first defined at {first}")));
            }
            map.insert(key.into_owned(), value.node);
            key_origins.push(key_origin);
        }
        for source in merges {
            merge_into(&mut map, source)?;
        }
        Ok((map, size, height))
    }
}

fn merge_into(map: &mut Map, source: Node) -> Result<(), Error> {
    if source.tag.is_some() {
        return Err(Error::new(
            source.origin,
            "the value of `<<` cannot have a tag",
        ));
    }
    match source.value {
        Value::Map(entries) => {
            for (key, value) in entries {
                map.entry(key).or_insert(value);
            }
            Ok(())
        }
        Value::List(items) => {
            for item in items {
                match item.value {
                    Value::Map(entries) if item.tag.is_none() => {
                        for (key, value) in entries {
                            map.entry(key).or_insert(value);
                        }
                    }
                    _ => {
                        return Err(Error::new(
                            item.origin,
                            "`<<` takes a map or a list of maps",
                        ));
                    }
                }
            }
            Ok(())
        }
        _ => Err(Error::new(
            source.origin,
            "`<<` takes a map or a list of maps",
        )),
    }
}
