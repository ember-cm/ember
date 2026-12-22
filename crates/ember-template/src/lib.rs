//! Template rendering with variables, filters and secret tracking.

mod crypt;
mod filters;
mod hostvars;
mod pyrandom;
mod shape;

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub use ember_model::Error;
use ember_model::{Map, Node, Origin, Shape, Tag, Value};
pub use hostvars::Hosts;
use minijinja::syntax::SyntaxConfig;
use minijinja::value::{Value as Jinja, ValueKind};
use minijinja::{Environment, UndefinedBehavior};

pub const OMIT: &str = "__ember_omit__";
pub const MANAGED: &str = "Managed by Ember: local changes will be overwritten";

#[derive(Clone, Debug)]
struct Resolved {
    value: Jinja,
    secret: bool,
}

#[derive(Debug)]
pub struct Templar<'a> {
    vars: &'a Map,
    env: Environment<'static>,
    bound: RefCell<HashMap<String, Resolved>>,
    probe: Arc<shape::Probe>,
    cache: RefCell<HashMap<String, Resolved>>,
    stack: RefCell<Vec<String>>,
    read_environment: Arc<AtomicBool>,
}

impl<'a> Templar<'a> {
    pub fn new(vars: &'a Map) -> Self {
        let mut env = Environment::new();
        env.set_undefined_behavior(UndefinedBehavior::Strict);
        env.set_syntax(
            SyntaxConfig::builder()
                .trim_blocks(true)
                .keep_trailing_newline(true)
                .build()
                .unwrap_or_default(),
        );
        env.add_global("omit", OMIT);
        env.add_global("managed", MANAGED);
        filters::register(&mut env);
        let read_environment = Arc::new(AtomicBool::new(false));
        filters::register_env(&mut env, Arc::clone(&read_environment));
        Self {
            vars,
            env,
            read_environment,
            bound: RefCell::new(HashMap::new()),
            probe: Arc::new(shape::Probe::default()),
            cache: RefCell::new(HashMap::new()),
            stack: RefCell::new(Vec::new()),
        }
    }

    #[must_use]
    pub fn with_hosts(mut self, hosts: Arc<Hosts>) -> Self {
        let object = hostvars::HostVars {
            hosts,
            secret: Arc::clone(&self.read_environment),
            probe: Arc::clone(&self.probe),
        };
        self.env.add_global("hostvars", Jinja::from_object(object));
        self
    }

    pub fn bind(&self, name: &str, node: &Node, secret: bool) {
        let resolved = Resolved {
            value: to_jinja(&node.value),
            secret: secret || matches!(node.tag, Some(Tag::Secret | Tag::Encrypted)),
        };
        self.bound.borrow_mut().insert(name.to_owned(), resolved);
        self.cache.borrow_mut().clear();
    }

    pub fn bind_shape(&self, name: &str, shape: Shape) {
        let resolved = Resolved {
            value: shape::Placeholder::value(shape, name.to_owned(), &self.probe),
            secret: false,
        };
        self.bound.borrow_mut().insert(name.to_owned(), resolved);
        self.cache.borrow_mut().clear();
    }

    pub fn unbind(&self, name: &str) {
        self.bound.borrow_mut().remove(name);
        self.cache.borrow_mut().clear();
    }

    pub fn used_shapes(&self) -> bool {
        self.probe.touched.load(Ordering::Relaxed)
    }

    pub fn used(&self, name: &str) -> bool {
        self.probe
            .roots
            .lock()
            .is_ok_and(|roots| roots.contains(name))
    }

    pub fn forget_shapes(&self) {
        self.probe.touched.store(false, Ordering::Relaxed);
    }

    fn watch<T>(
        &self,
        origin: &Origin,
        missing: &[String],
        run: impl FnOnce() -> Result<T, minijinja::Error>,
    ) -> Result<Option<T>, Error> {
        let before = self.probe.touched.swap(false, Ordering::Relaxed);
        let _ = self.probe.take_missed();
        let result = run();
        let here = self.probe.touched.load(Ordering::Relaxed);
        self.probe.touched.store(before || here, Ordering::Relaxed);
        match result {
            Ok(value) => Ok(Some(value)),
            Err(error) if here && error.kind() != minijinja::ErrorKind::UndefinedError => Ok(None),
            Err(error) => {
                let mut out = convert_error(&error, origin, missing);
                if error.kind() == minijinja::ErrorKind::UndefinedError {
                    if let Some(missed) = self.probe.take_missed() {
                        out.hint = Some(missed);
                    }
                }
                Err(out)
            }
        }
    }

    fn unknown(&self, origin: &Origin) -> Jinja {
        self.probe.touched.store(true, Ordering::Relaxed);
        shape::Placeholder::value(Shape::Unknown, format!("value at {origin}"), &self.probe)
    }

    pub fn render(&self, node: &Node) -> Result<Option<Node>, Error> {
        if node.tag == Some(Tag::Encrypted) {
            return Ok(Some(node.clone()));
        }
        let value = match &node.value {
            Value::Str(text) if has_template(text) => {
                let (value, secret) = self.string(text, &node.origin)?;
                if value.as_str() == Some(OMIT) {
                    return Ok(None);
                }
                let tag = if secret || node.tag == Some(Tag::Secret) {
                    Some(Tag::Secret)
                } else {
                    None
                };
                return Ok(Some(Node {
                    value: from_jinja(&value, &node.origin)?,
                    tag,
                    origin: node.origin.clone(),
                }));
            }
            Value::List(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    if let Some(item) = self.render(item)? {
                        out.push(item);
                    }
                }
                Value::List(out)
            }
            Value::Map(entries) => {
                let mut out = Map::new();
                for (key, value) in entries {
                    if let Some(value) = self.render(value)? {
                        out.insert(key.clone(), value);
                    }
                }
                Value::Map(out)
            }
            other => other.clone(),
        };
        Ok(Some(Node {
            value,
            tag: node.tag.clone(),
            origin: node.origin.clone(),
        }))
    }

    pub fn variable(&self, name: &str, origin: &Origin) -> Result<Option<Node>, Error> {
        Ok(match self.resolve(name, origin)? {
            Some(resolved) => Some(Node {
                value: from_jinja(&resolved.value, origin)?,
                tag: resolved.secret.then_some(Tag::Secret),
                origin: self
                    .vars
                    .get(name)
                    .map_or_else(|| origin.clone(), |node| node.origin.clone()),
            }),
            None => None,
        })
    }

    pub fn references(&self, node: &Node) -> Vec<String> {
        let mut found = Vec::new();
        self.collect_references(node, &mut found);
        found.sort();
        found.dedup();
        found
    }

    pub fn condition_references(&self, expression: &str) -> Vec<String> {
        let mut found: Vec<String> = self
            .env
            .compile_expression(expression)
            .map(|compiled| compiled.undeclared_variables(true).into_iter().collect())
            .unwrap_or_default();
        found.sort();
        found
    }

    fn collect_references(&self, node: &Node, found: &mut Vec<String>) {
        match &node.value {
            Value::Str(text) if has_template(text) => {
                if let Ok(template) = self.env.template_from_str(text) {
                    found.extend(template.undeclared_variables(true));
                }
            }
            Value::List(items) => {
                for item in items {
                    self.collect_references(item, found);
                }
            }
            Value::Map(entries) => {
                for entry in entries.values() {
                    self.collect_references(entry, found);
                }
            }
            _ => {}
        }
    }

    pub fn template(&self, text: &str, origin: &Origin) -> Result<(String, bool), Error> {
        let template = self
            .env
            .template_from_str(text)
            .map_err(|error| convert_error(&error, origin, &[]))?;
        let names = template.undeclared_variables(false);
        let (context, mut secret, missing) = self.context(&names, origin)?;
        self.read_environment.store(false, Ordering::Relaxed);
        let rendered = self.watch(origin, &missing, || template.render(context));
        secret |= self.read_environment.swap(false, Ordering::Relaxed);
        let Some(mut out) = rendered? else {
            return Ok((self.unknown(origin).to_string(), secret));
        };
        let wanted = trailing_newlines(text);
        let have = trailing_newlines(&out);
        if wanted > have {
            out.push_str(&"\n".repeat(wanted - have));
        }
        Ok((out, secret))
    }

    pub fn condition(&self, node: &Node) -> Result<(bool, bool), Error> {
        match &node.value {
            Value::Bool(flag) => Ok((*flag, false)),
            Value::Str(expression) => {
                if has_template(expression) {
                    return Err(Error::new(
                        node.origin.clone(),
                        "conditions are expressions without {{ }}",
                    )
                    .hint("write `when: x == 1` instead of `when: \"{{ x == 1 }}\"`"));
                }
                let (value, secret) = self.expression(expression, &node.origin)?;
                Ok((value.is_true(), secret))
            }
            Value::List(items) => {
                let mut secret = false;
                for item in items {
                    let (ok, item_secret) = self.condition(item)?;
                    secret |= item_secret;
                    if !ok {
                        return Ok((false, secret));
                    }
                }
                Ok((true, secret))
            }
            _ => Err(Error::new(
                node.origin.clone(),
                "a condition must be an expression, true or false, or a list of them",
            )),
        }
    }

    fn string(&self, text: &str, origin: &Origin) -> Result<(Jinja, bool), Error> {
        let text = literal_backslashes(text);
        if let Some(expression) = single_expression(&text) {
            return self.expression(expression, origin);
        }
        let (out, secret) = self.template(&text, origin)?;
        Ok((Jinja::from(out), secret))
    }

    fn expression(&self, expression: &str, origin: &Origin) -> Result<(Jinja, bool), Error> {
        let compiled = self
            .env
            .compile_expression(expression)
            .map_err(|error| convert_error(&error, origin, &[]))?;
        let names = compiled.undeclared_variables(false);
        let (context, mut secret, missing) = self.context(&names, origin)?;
        self.read_environment.store(false, Ordering::Relaxed);
        let evaluated = self.watch(origin, &missing, || compiled.eval(context));
        secret |= self.read_environment.swap(false, Ordering::Relaxed);
        let Some(value) = evaluated? else {
            return Ok((self.unknown(origin), secret));
        };
        if value.is_undefined() {
            let mut error = undefined(origin, &missing, None);
            if let Some(missed) = self.probe.take_missed() {
                error.hint = Some(missed);
            }
            return Err(error);
        }
        Ok((value, secret))
    }

    fn context(
        &self,
        names: &HashSet<String>,
        origin: &Origin,
    ) -> Result<(Jinja, bool, Vec<String>), Error> {
        let mut secret = false;
        let mut pairs = Vec::with_capacity(names.len());
        let mut missing = Vec::new();
        let mut sorted: Vec<&String> = names.iter().collect();
        sorted.sort();
        for name in sorted {
            match self.resolve(name, origin)? {
                Some(resolved) => {
                    secret |= resolved.secret;
                    pairs.push((name.clone(), resolved.value));
                }
                None => {
                    if self
                        .env
                        .globals()
                        .all(|(global, _)| global != name.as_str())
                    {
                        missing.push(name.clone());
                    }
                }
            }
        }
        Ok((Jinja::from_pairs(pairs), secret, missing))
    }

    fn resolve(&self, name: &str, origin: &Origin) -> Result<Option<Resolved>, Error> {
        if let Some(found) = self.bound.borrow().get(name) {
            return Ok(Some(found.clone()));
        }
        if let Some(found) = self.cache.borrow().get(name) {
            return Ok(Some(found.clone()));
        }
        let Some(node) = self.vars.get(name) else {
            return Ok(None);
        };
        if self.stack.borrow().iter().any(|entry| entry == name) {
            let chain = {
                let stack = self.stack.borrow();
                let mut chain: Vec<&str> = stack.iter().map(String::as_str).collect();
                chain.push(name);
                chain.join(" -> ")
            };
            return Err(
                Error::new(origin.clone(), format!("`{name}` refers to itself"))
                    .hint(format!("the chain is {chain}")),
            );
        }
        self.stack.borrow_mut().push(name.to_owned());
        let result = self.convert(node);
        self.stack.borrow_mut().pop();
        let (value, secret) = result?;
        let resolved = Resolved { value, secret };
        self.cache
            .borrow_mut()
            .insert(name.to_owned(), resolved.clone());
        Ok(Some(resolved))
    }

    fn convert(&self, node: &Node) -> Result<(Jinja, bool), Error> {
        let marked = matches!(node.tag, Some(Tag::Encrypted | Tag::Secret));
        match &node.value {
            Value::Str(text) if node.tag == Some(Tag::Encrypted) => {
                Ok((Jinja::from(text.as_str()), true))
            }
            Value::Str(text) if has_template(text) => {
                let (value, secret) = self.string(text, &node.origin)?;
                Ok((value, secret || marked))
            }
            Value::List(items) => {
                let mut secret = marked;
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    let (value, item_secret) = self.convert(item)?;
                    secret |= item_secret;
                    out.push(value);
                }
                Ok((Jinja::from(out), secret))
            }
            Value::Map(entries) => {
                let mut secret = marked;
                let mut pairs = Vec::with_capacity(entries.len());
                for (key, value) in entries {
                    let (value, item_secret) = self.convert(value)?;
                    secret |= item_secret;
                    pairs.push((key.clone(), value));
                }
                Ok((Jinja::from_pairs(pairs), secret))
            }
            scalar => Ok((to_jinja(scalar), marked)),
        }
    }
}

pub fn has_template(text: &str) -> bool {
    text.contains("{{") || text.contains("{%") || text.contains("{#")
}

fn trailing_newlines(text: &str) -> usize {
    text.len() - text.trim_end_matches('\n').len()
}

fn literal_backslashes(text: &str) -> Cow<'_, str> {
    if !text.contains('\\') || !text.contains("{{") {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut chars = text.chars().peekable();
    let mut in_expression = false;
    while let Some(c) = chars.next() {
        out.push(c);
        if !in_expression {
            if c == '{' && chars.peek() == Some(&'{') {
                out.push('{');
                chars.next();
                in_expression = true;
            }
            continue;
        }
        match c {
            '}' if chars.peek() == Some(&'}') => {
                out.push('}');
                chars.next();
                in_expression = false;
            }
            '\'' | '"' => {
                while let Some(inner) = chars.next() {
                    out.push(inner);
                    if inner == '\\' {
                        out.push('\\');
                        if let Some(escaped) = chars.next() {
                            out.push(escaped);
                            if escaped == '\\' {
                                out.push('\\');
                            }
                        }
                    } else if inner == c {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    Cow::Owned(out)
}

fn single_expression(text: &str) -> Option<&str> {
    let inner = text.strip_prefix("{{")?.strip_suffix("}}")?;
    if inner.contains("{{") || inner.contains("}}") || inner.contains("{%") || inner.contains("{#")
    {
        return None;
    }
    if inner.starts_with('-') || inner.ends_with('-') {
        return None;
    }
    Some(inner)
}

pub(crate) fn to_jinja(value: &Value) -> Jinja {
    match value {
        Value::Null => Jinja::from(()),
        Value::Bool(flag) => Jinja::from(*flag),
        Value::Int(number) => Jinja::from(*number),
        Value::Float(number) => Jinja::from(*number),
        Value::Str(text) => Jinja::from(text.as_str()),
        Value::List(items) => Jinja::from(
            items
                .iter()
                .map(|node| to_jinja(&node.value))
                .collect::<Vec<_>>(),
        ),
        Value::Map(entries) => Jinja::from_pairs(
            entries
                .iter()
                .map(|(key, node)| (key.clone(), to_jinja(&node.value))),
        ),
    }
}

pub(crate) fn from_jinja(value: &Jinja, origin: &Origin) -> Result<Value, Error> {
    let node = |value: Value| Node {
        value,
        tag: None,
        origin: origin.clone(),
    };
    Ok(match value.kind() {
        ValueKind::Undefined => return Err(undefined(origin, &[], None)),
        ValueKind::None => Value::Null,
        ValueKind::Bool => Value::Bool(value.is_true()),
        ValueKind::Number => {
            if value.is_integer() {
                match i64::try_from(value.clone()) {
                    Ok(number) => Value::Int(number),
                    Err(_) => Value::Float(f64::try_from(value.clone()).unwrap_or(f64::NAN)),
                }
            } else {
                Value::Float(f64::try_from(value.clone()).unwrap_or(f64::NAN))
            }
        }
        ValueKind::String => Value::Str(value.as_str().unwrap_or_default().to_owned()),
        ValueKind::Bytes => {
            Value::Str(String::from_utf8_lossy(value.as_bytes().unwrap_or_default()).into_owned())
        }
        ValueKind::Seq | ValueKind::Iterable => {
            let iter = value
                .try_iter()
                .map_err(|error| convert_error(&error, origin, &[]))?;
            let mut items = Vec::new();
            for item in iter {
                items.push(node(from_jinja(&item, origin)?));
            }
            Value::List(items)
        }
        ValueKind::Map => {
            let iter = value
                .try_iter()
                .map_err(|error| convert_error(&error, origin, &[]))?;
            let mut entries = Map::new();
            for key in iter {
                let item = value
                    .get_item(&key)
                    .map_err(|error| convert_error(&error, origin, &[]))?;
                let key = key.as_str().map_or_else(|| key.to_string(), str::to_owned);
                entries.insert(key, node(from_jinja(&item, origin)?));
            }
            Value::Map(entries)
        }
        _ => Value::Str(value.to_string()),
    })
}

fn undefined(origin: &Origin, missing: &[String], detail: Option<&str>) -> Error {
    let error = Error::new(origin.clone(), "a value is undefined");
    let named = detail
        .and_then(|detail| detail.strip_prefix('`'))
        .and_then(|rest| rest.split_once('`'))
        .map(|(name, _)| name);
    let names: Vec<&str> = match named {
        Some(name) => vec![name],
        None => missing.iter().map(String::as_str).collect(),
    };
    if let [name] = names.as_slice() {
        if let Some(hint) = renamed(name) {
            return error.hint(hint);
        }
    }
    match names.as_slice() {
        [] => error,
        names => error.hint(format!(
            "not defined: {}",
            names
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

const FACTS: &[(&str, &str)] = &[
    ("ansible_distribution_release", "facts.os.codename"),
    ("ansible_lsb", "facts.os.codename"),
    ("ansible_distribution", "facts.os.id"),
    ("ansible_distribution_version", "facts.os.version"),
    ("ansible_distribution_major_version", "facts.os.major"),
    ("ansible_os_family", "facts.os.family"),
    ("ansible_kernel", "facts.os.kernel"),
    ("ansible_architecture", "facts.architecture"),
    ("ansible_machine", "facts.architecture"),
    ("ansible_hostname", "facts.hostname"),
    ("ansible_nodename", "facts.hostname"),
    ("ansible_processor_vcpus", "facts.cpu.count"),
    ("ansible_processor_nproc", "facts.cpu.count"),
    ("ansible_memtotal_mb", "facts.memory.total_mb"),
    ("ansible_service_mgr", "facts.service_manager"),
    ("ansible_user_id", "facts.user.name"),
    ("ansible_user_uid", "facts.user.uid"),
    ("ansible_user_dir", "facts.user.home"),
];

fn renamed(name: &str) -> Option<String> {
    if name == "ansible_managed" {
        return Some("use `managed` for the managed-file notice".to_owned());
    }
    if name == "ansible_facts" {
        return Some("facts are under `facts`, such as `facts.os.codename`".to_owned());
    }
    if name == "ansible_check_mode" {
        return Some("use `check_mode`, which is true in `ember run --check`".to_owned());
    }
    if name == "ansible_host" {
        return Some("a host's address is `connection.host`".to_owned());
    }
    FACTS
        .iter()
        .find(|(old, _)| *old == name)
        .map(|(_, new)| format!("facts are under `facts`: use `{new}`"))
}

fn convert_error(error: &minijinja::Error, origin: &Origin, missing: &[String]) -> Error {
    if error.kind() == minijinja::ErrorKind::UndefinedError {
        let mut out = undefined(origin, missing, error.detail());
        if let Some(detail) = error.detail() {
            out.message = format!("a value is undefined: {detail}");
        }
        return shift(out, error.line());
    }
    let message = match error.detail() {
        Some(detail) => format!("{}: {detail}", error.kind()),
        None => error.kind().to_string(),
    };
    let mut out = Error::new(origin.clone(), message);
    if error.kind() == minijinja::ErrorKind::UnknownFunction
        && error
            .detail()
            .is_some_and(|detail| detail.contains("lookup"))
    {
        out = out.hint(
            "read environment variables with env('NAME'); fetch data at run time with the uri module",
        );
    }
    if error
        .detail()
        .is_some_and(|detail| detail.contains("% operator") && detail.contains("string"))
    {
        out = out.hint("format text with a filter: '%02d' | format(value)");
    }
    shift(out, error.line())
}

fn shift(mut error: Error, line: Option<usize>) -> Error {
    if let Some(line) = line.filter(|line| *line > 1) {
        let extra = u32::try_from(line - 1).unwrap_or(u32::MAX);
        error.origin.line = error.origin.line.saturating_add(extra);
        error.origin.column = 1;
    }
    error
}
