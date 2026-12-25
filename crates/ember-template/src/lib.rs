//! Template rendering with variables, filters and secret tracking.

mod crypt;
mod filters;
mod hostvars;
mod ip;
mod lazy;
mod lookup;
mod pyrandom;
mod shape;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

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
pub(crate) struct Core {
    vars: Arc<Map>,
    env: Environment<'static>,
    bound: Arc<Mutex<HashMap<String, Resolved>>>,
    hidden: Arc<Mutex<HashMap<String, String>>>,
    generation: Arc<AtomicU64>,
    probe: Arc<shape::Probe>,
    cache: Mutex<(u64, HashMap<String, Resolved>)>,
    stack: Mutex<Vec<String>>,
    tainted: Arc<AtomicBool>,
    files: Arc<lookup::Files>,
    failure: Mutex<Option<Error>>,
}

#[derive(Debug)]
pub struct Templar<'a> {
    core: Arc<Core>,
    vars: PhantomData<&'a Map>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl<'a> Templar<'a> {
    pub fn new(vars: &'a Map) -> Self {
        Self::shared(Arc::new(vars.clone()))
    }

    pub fn shared(vars: Arc<Map>) -> Self {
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
        ip::register(&mut env);
        let tainted = Arc::new(AtomicBool::new(false));
        filters::register_env(&mut env, Arc::clone(&tainted));
        let probe = Arc::new(shape::Probe::default());
        filters::register_hashing(&mut env, Arc::clone(&probe));
        let root = match vars.get("playbook_dir").map(|node| &node.value) {
            Some(Value::Str(dir)) => Some(std::path::PathBuf::from(dir)),
            _ => None,
        };
        let files = Arc::new(lookup::Files::new(root));
        lookup::register(&mut env, &files, &probe, &tainted);
        Self {
            core: Arc::new(Core {
                vars,
                env,
                tainted,
                bound: Arc::new(Mutex::new(HashMap::new())),
                hidden: Arc::new(Mutex::new(HashMap::new())),
                generation: Arc::new(AtomicU64::new(0)),
                probe,
                files,
                cache: Mutex::new((0, HashMap::new())),
                stack: Mutex::new(Vec::new()),
                failure: Mutex::new(None),
            }),
            vars: PhantomData,
        }
    }

    #[must_use]
    pub fn with_hosts(mut self, hosts: Arc<Hosts>) -> Self {
        if let Some(core) = Arc::get_mut(&mut self.core) {
            let object = hostvars::HostVars {
                hosts,
                secret: Arc::clone(&core.tainted),
                probe: Arc::clone(&core.probe),
            };
            core.env.add_global("hostvars", Jinja::from_object(object));
        }
        self
    }

    pub fn layered(&self, vars: Map) -> Templar<'_> {
        let core = &self.core;
        Templar {
            core: Arc::new(Core {
                vars: Arc::new(vars),
                env: core.env.clone(),
                bound: Arc::clone(&core.bound),
                hidden: Arc::clone(&core.hidden),
                generation: Arc::clone(&core.generation),
                probe: Arc::clone(&core.probe),
                tainted: Arc::clone(&core.tainted),
                files: Arc::clone(&core.files),
                cache: Mutex::new((0, HashMap::new())),
                stack: Mutex::new(Vec::new()),
                failure: Mutex::new(None),
            }),
            vars: PhantomData,
        }
    }

    #[must_use]
    pub fn running(self) -> Self {
        self.core.probe.running.store(true, Ordering::Relaxed);
        self
    }

    pub fn bind(&self, name: &str, node: &Node, secret: bool) {
        let resolved = Resolved {
            value: to_jinja(&node.value),
            secret: secret
                || matches!(
                    node.tag,
                    Some(Tag::Secret | Tag::Encrypted | Tag::Decrypted)
                ),
        };
        lock(&self.core.bound).insert(name.to_owned(), resolved);
        self.core.generation.fetch_add(1, Ordering::Relaxed);
    }

    pub fn bind_shape(&self, name: &str, shape: Shape) {
        let resolved = Resolved {
            value: shape::Placeholder::value(shape, name.to_owned(), &self.core.probe),
            secret: false,
        };
        lock(&self.core.bound).insert(name.to_owned(), resolved);
        self.core.generation.fetch_add(1, Ordering::Relaxed);
    }

    pub fn hide(&self, name: &str, hint: String) {
        lock(&self.core.hidden).insert(name.to_owned(), hint);
    }

    pub fn unbind(&self, name: &str) {
        lock(&self.core.bound).remove(name);
        self.core.generation.fetch_add(1, Ordering::Relaxed);
    }

    pub fn used_shapes(&self) -> bool {
        self.core.probe.touched.load(Ordering::Relaxed)
    }

    pub fn used(&self, name: &str) -> bool {
        self.core
            .probe
            .roots
            .lock()
            .is_ok_and(|roots| roots.contains(name))
    }

    pub fn shapes_used(&self) -> Vec<String> {
        let mut roots: Vec<String> = self
            .core
            .probe
            .roots
            .lock()
            .map(|roots| roots.iter().cloned().collect())
            .unwrap_or_default();
        roots.sort();
        roots
    }

    pub fn forget_shapes(&self) {
        self.core.probe.touched.store(false, Ordering::Relaxed);
    }

    pub fn render(&self, node: &Node) -> Result<Option<Node>, Error> {
        self.core.render(node)
    }

    pub fn variable(&self, name: &str, origin: &Origin) -> Result<Option<Node>, Error> {
        let core = &self.core;
        let outer = core.tainted.swap(false, Ordering::Relaxed);
        let result = core.resolve(name, origin).and_then(|resolved| {
            resolved
                .map(|resolved| {
                    from_jinja(&resolved.value, origin).map(|value| (value, resolved.secret))
                })
                .transpose()
        });
        let late = core.tainted.swap(outer, Ordering::Relaxed);
        if let Some(error) = core.take_failure() {
            return Err(error);
        }
        Ok(result?.map(|(value, secret)| Node {
            value,
            tag: (secret || late).then_some(Tag::Secret),
            origin: core
                .vars
                .get(name)
                .map_or_else(|| origin.clone(), |node| node.origin.clone()),
        }))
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
            .core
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
                if let Ok(template) = self.core.env.template_from_str(text) {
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
        self.core.template(text, origin)
    }

    pub fn condition(&self, node: &Node) -> Result<(bool, bool), Error> {
        self.core.condition(node)
    }
}

impl Core {
    pub(crate) fn taint(&self) {
        self.tainted.store(true, Ordering::Relaxed);
    }

    pub(crate) fn fail(&self, error: Error) {
        let mut failure = lock(&self.failure);
        if failure.is_none() {
            *failure = Some(error);
        }
    }

    fn take_failure(&self) -> Option<Error> {
        lock(&self.failure).take()
    }

    fn watch<T>(
        self: &Arc<Self>,
        origin: &Origin,
        missing: &[String],
        run: impl FnOnce() -> Result<T, minijinja::Error>,
    ) -> Result<Option<T>, Error> {
        let before = self.probe.touched.swap(false, Ordering::Relaxed);
        let _ = self.probe.take_missed();
        self.files.enter(origin, Arc::downgrade(self));
        let result = run();
        self.files.leave();
        let here = self.probe.touched.load(Ordering::Relaxed);
        self.probe.touched.store(before || here, Ordering::Relaxed);
        if let Some(error) = self.take_failure() {
            return Err(error);
        }
        match result {
            Ok(value) => Ok(Some(value)),
            Err(error) if here && error.kind() != minijinja::ErrorKind::UndefinedError => Ok(None),
            Err(error) => {
                let missed = if error.kind() == minijinja::ErrorKind::UndefinedError {
                    self.probe.take_missed()
                } else {
                    None
                };
                if here && missed.is_none() && missing.is_empty() && error.detail().is_none() {
                    return Ok(None);
                }
                let mut out = convert_error(&error, origin, missing);
                if missed.is_some() {
                    out.hint = missed;
                } else if let Some(hint) = self.hidden_hint(missing) {
                    out.hint = Some(hint);
                }
                Err(out)
            }
        }
    }

    fn hidden_hint(&self, missing: &[String]) -> Option<String> {
        let hidden = lock(&self.hidden);
        missing.iter().find_map(|name| hidden.get(name).cloned())
    }

    fn unknown(&self, origin: &Origin) -> Jinja {
        self.probe.touched.store(true, Ordering::Relaxed);
        shape::Placeholder::value(Shape::Unknown, format!("value at {origin}"), &self.probe)
    }

    fn render(self: &Arc<Self>, node: &Node) -> Result<Option<Node>, Error> {
        match node.tag {
            Some(Tag::Encrypted) => {
                self.probe.touched.store(true, Ordering::Relaxed);
                return Ok(Some(node.clone()));
            }
            Some(Tag::Decrypted) => return Ok(Some(node.clone())),
            _ => {}
        }
        let value = match &node.value {
            Value::Str(text) if has_template(text) => {
                let outer = self.tainted.swap(false, Ordering::Relaxed);
                let result = self.string(text, &node.origin).and_then(|(value, secret)| {
                    if value.as_str() == Some(OMIT) {
                        return Ok(None);
                    }
                    from_jinja(&value, &node.origin).map(|plain| Some((plain, secret)))
                });
                let late = self.tainted.swap(outer, Ordering::Relaxed);
                if let Some(error) = self.take_failure() {
                    return Err(error);
                }
                let Some((value, secret)) = result? else {
                    return Ok(None);
                };
                let tag = if secret || late || node.tag == Some(Tag::Secret) {
                    Some(Tag::Secret)
                } else {
                    None
                };
                return Ok(Some(Node {
                    value,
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

    fn template(self: &Arc<Self>, text: &str, origin: &Origin) -> Result<(String, bool), Error> {
        let template = self
            .env
            .template_from_str(text)
            .map_err(|error| convert_error(&error, origin, &[]))?;
        let names = template.undeclared_variables(false);
        let outer = self.tainted.swap(false, Ordering::Relaxed);
        let (context, missing) = self.context(&names, origin);
        let rendered = self.watch(origin, &missing, || template.render(context));
        let secret = self.tainted.swap(outer, Ordering::Relaxed);
        let rendered = rendered?;
        let Some(mut out) = rendered else {
            return Ok((self.unknown(origin).to_string(), secret));
        };
        let wanted = trailing_newlines(text);
        let have = trailing_newlines(&out);
        if wanted > have {
            out.push_str(&"\n".repeat(wanted - have));
        }
        Ok((out, secret))
    }

    fn condition(self: &Arc<Self>, node: &Node) -> Result<(bool, bool), Error> {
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

    fn string(self: &Arc<Self>, text: &str, origin: &Origin) -> Result<(Jinja, bool), Error> {
        let text = literal_backslashes(text);
        if let Some(expression) = single_expression(&text) {
            return self.expression(expression, origin);
        }
        let (out, secret) = self.template(&text, origin)?;
        Ok((Jinja::from(out), secret))
    }

    fn expression(
        self: &Arc<Self>,
        expression: &str,
        origin: &Origin,
    ) -> Result<(Jinja, bool), Error> {
        let compiled = self
            .env
            .compile_expression(expression)
            .map_err(|error| convert_error(&error, origin, &[]))?;
        let names = compiled.undeclared_variables(false);
        let outer = self.tainted.swap(false, Ordering::Relaxed);
        let touched = self.probe.touched.swap(false, Ordering::Relaxed);
        let (context, missing) = self.context(&names, origin);
        let evaluated = self.watch(origin, &missing, || compiled.eval(context));
        let here = self.probe.touched.fetch_or(touched, Ordering::Relaxed);
        let secret = self.tainted.swap(outer, Ordering::Relaxed);
        let evaluated = evaluated?;
        let Some(value) = evaluated else {
            return Ok((self.unknown(origin), secret));
        };
        if value.is_undefined() {
            let missed = self.probe.take_missed();
            if here && missed.is_none() && missing.is_empty() {
                return Ok((self.unknown(origin), secret));
            }
            let mut error = undefined(origin, &missing, None);
            if missed.is_some() {
                error.hint = missed;
            } else if let Some(hint) = self.hidden_hint(&missing) {
                error.hint = Some(hint);
            }
            return Err(error);
        }
        Ok((value, secret))
    }

    fn context(self: &Arc<Self>, names: &HashSet<String>, origin: &Origin) -> (Jinja, Vec<String>) {
        let bound = lock(&self.bound);
        let mut missing: Vec<String> = names
            .iter()
            .filter(|name| {
                !bound.contains_key(name.as_str()) && !self.vars.contains_key(name.as_str())
            })
            .filter(|name| {
                self.env
                    .globals()
                    .all(|(global, _)| global != name.as_str())
            })
            .cloned()
            .collect();
        missing.sort();
        let scope = lazy::Scope {
            core: Arc::downgrade(self),
            origin: origin.clone(),
        };
        (Jinja::from_object(scope), missing)
    }

    pub(crate) fn resolve_read(self: &Arc<Self>, name: &str, origin: &Origin) -> Option<Jinja> {
        match self.resolve(name, origin) {
            Ok(Some(resolved)) => {
                if resolved.secret {
                    self.taint();
                }
                Some(resolved.value)
            }
            Ok(None) => None,
            Err(error) => {
                self.fail(error);
                None
            }
        }
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, (u64, HashMap<String, Resolved>)> {
        let generation = self.generation.load(Ordering::Relaxed);
        let mut cache = lock(&self.cache);
        if cache.0 != generation {
            *cache = (generation, HashMap::new());
        }
        cache
    }

    fn cached(&self, key: &str) -> Option<Resolved> {
        self.cache().1.get(key).cloned()
    }

    fn remember(&self, key: String, resolved: &Resolved) {
        self.cache().1.insert(key, resolved.clone());
    }

    fn resolve(self: &Arc<Self>, name: &str, origin: &Origin) -> Result<Option<Resolved>, Error> {
        if let Some(found) = lock(&self.bound).get(name) {
            return Ok(Some(found.clone()));
        }
        let vars = Arc::clone(&self.vars);
        let Some(node) = vars.get(name) else {
            return Ok(None);
        };
        self.value_at(vec![lazy::Part::Key(name.to_owned())], node, false)
            .map(Some)
            .map_err(|mut error| {
                if error.origin.line == 0 {
                    error.origin = origin.clone();
                }
                error
            })
    }

    pub(crate) fn value_at(
        self: &Arc<Self>,
        path: Vec<lazy::Part>,
        node: &Node,
        marked: bool,
    ) -> Result<Resolved, Error> {
        let marked = marked
            || matches!(
                node.tag,
                Some(Tag::Encrypted | Tag::Decrypted | Tag::Secret)
            );
        match &node.value {
            Value::Map(_) | Value::List(_) => Ok(Resolved {
                value: Jinja::from_object(lazy::Lazy {
                    core: Arc::downgrade(self),
                    list: matches!(node.value, Value::List(_)),
                    path,
                    marked,
                }),
                secret: false,
            }),
            Value::Str(_) if node.tag == Some(Tag::Encrypted) => Ok(Resolved {
                value: self.unknown(&node.origin),
                secret: true,
            }),
            Value::Str(text) if node.tag == Some(Tag::Decrypted) => Ok(Resolved {
                value: Jinja::from(text.as_str()),
                secret: true,
            }),
            Value::Str(text) if has_template(text) => {
                let key = lazy::shown(&path);
                if let Some(found) = self.cached(&key) {
                    return Ok(found);
                }
                let looping = lock(&self.stack).contains(&key);
                if looping {
                    let chain = {
                        let stack = lock(&self.stack);
                        let mut chain: Vec<&str> = stack.iter().map(String::as_str).collect();
                        chain.push(&key);
                        chain.join(" -> ")
                    };
                    return Err(Error::new(
                        node.origin.clone(),
                        format!("`{key}` refers to itself"),
                    )
                    .hint(format!("the chain is {chain}")));
                }
                lock(&self.stack).push(key.clone());
                let result = self.string(text, &node.origin);
                lock(&self.stack).pop();
                let (value, secret) = result?;
                let resolved = Resolved {
                    value,
                    secret: secret || marked,
                };
                self.remember(key, &resolved);
                Ok(resolved)
            }
            scalar => Ok(Resolved {
                value: to_jinja(scalar),
                secret: marked,
            }),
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
    if let [name] = names.as_slice()
        && let Some(hint) = renamed(name)
    {
        return error.hint(hint);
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
            "lookups are functions: file('name'), template('name.j2'), pipe('command'), password('path') and env('NAME')",
        );
    }
    if error
        .detail()
        .is_some_and(|detail| detail.contains("% operator") && detail.contains("string"))
    {
        out = out.hint("format text with a filter: '%02d' | format(value)");
    }
    if error.detail().is_some_and(|detail| {
        ["include", "extends", "import", "from"]
            .iter()
            .any(|statement| detail == format!("unknown statement {statement}"))
    }) {
        out = out.hint("a template cannot read other template files; use a macro in the same file");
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
