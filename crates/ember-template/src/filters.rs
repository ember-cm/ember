use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use minijinja::value::{Kwargs, Rest, Value, ValueKind};
use minijinja::{Environment, Error, ErrorKind};
use regex::{Captures, Regex, RegexBuilder};

use crate::crypt;
use crate::pyrandom::PyRandom;

pub(crate) fn register(env: &mut Environment<'static>) {
    env.set_unknown_method_callback(|state, value, method, args| {
        match minijinja_contrib::pycompat::unknown_method_callback(state, value, method, args) {
            Err(error)
                if error.kind() == ErrorKind::UnknownMethod && MUTATING.contains(&method) =>
            {
                Err(invalid(format!(
                    "values cannot be changed in place, so `{method}()` is not available; \
                     collect into a namespace instead: \
                     {{% set ns = namespace(items=[]) %}} … {{% set ns.items = ns.items + [x] %}}"
                )))
            }
            other => other,
        }
    });
    env.add_filter("bool", to_bool);
    env.add_filter("comment", comment);
    env.add_filter("b64decode", b64decode);
    env.add_filter("b64encode", b64encode);
    env.add_filter("dict2items", dict2items);
    env.add_filter("items2dict", items2dict);
    env.add_filter("to_json", to_json);
    env.add_filter("to_nice_json", to_nice_json);
    env.add_filter("from_json", from_json);
    env.add_filter("regex_replace", regex_replace);
    env.add_filter("regex_search", regex_search);
    env.add_filter("subelements", subelements);
    env.add_filter("flatten", flatten);
    env.add_filter("basename", basename);
    env.add_filter("dirname", dirname);
    env.add_filter("random", random);
    env.add_filter("ternary", ternary);
    env.add_filter("combine", combine);
    env.add_filter("mandatory", mandatory);
    env.add_filter("quote", quote);
    env.add_filter("urlencode", urlencode);
    env.add_filter("int", to_int);
    env.add_filter("to_yaml", to_yaml);
    env.add_filter("from_yaml", from_yaml);
    env.add_filter("regex_findall", regex_findall);
    env.add_filter("json_query", json_query);
    env.add_filter("hash", hash);
    env.add_filter("checksum", |value: Value| digest(&value, "sha1"));
    env.add_filter("union", |a: Value, b: Value| combined(&a, &b, Sets::Union));
    env.add_filter("intersect", |a: Value, b: Value| {
        combined(&a, &b, Sets::Intersect)
    });
    env.add_filter("difference", |a: Value, b: Value| {
        combined(&a, &b, Sets::Difference)
    });
    env.add_filter("symmetric_difference", |a: Value, b: Value| {
        combined(&a, &b, Sets::Symmetric)
    });
    env.add_test("changed", |value: Value| field(&value, "changed"));
    env.add_test("failed", |value: Value| field(&value, "failed"));
    env.add_test("skipped", |value: Value| field(&value, "skipped"));
    env.add_test("succeeded", |value: Value| !field(&value, "failed"));
    env.add_test("success", |value: Value| !field(&value, "failed"));
    env.add_test("search", search);
    env.add_test("match", matches);
    env.add_test("regex", regex_test);
}

pub(crate) fn register_hashing(env: &mut Environment<'static>, probe: Arc<crate::shape::Probe>) {
    env.add_filter(
        "password_hash",
        move |value: Value, kind: Option<String>, salt: Option<Value>, kwargs: Kwargs| {
            if probe.running.load(Ordering::Relaxed) {
                return password_hash(value, kind, salt, kwargs).map(Value::from);
            }
            let _: Option<u32> = kwargs.get("rounds")?;
            kwargs.assert_all_used()?;
            probe.touched.store(true, Ordering::Relaxed);
            Ok(crate::shape::Placeholder::value(
                ember_model::Shape::Unknown,
                "a password hash, made during the run".to_owned(),
                &probe,
            ))
        },
    );
}

pub(crate) fn register_env(env: &mut Environment<'static>, read: Arc<AtomicBool>) {
    env.add_function(
        "env",
        move |name: String, default: Option<String>, kwargs: Kwargs| {
            read.store(true, Ordering::Relaxed);
            let default = match default {
                Some(default) => Some(default),
                None => kwargs.get("default")?,
            };
            kwargs.assert_all_used()?;
            match std::env::var(&name) {
                Ok(value) => Ok(value),
                Err(std::env::VarError::NotPresent) => default.ok_or_else(|| {
                    invalid(format!(
                        "environment variable `{name}` is not set; \
                     pass a default to allow this: env('{name}', '')"
                    ))
                }),
                Err(std::env::VarError::NotUnicode(_)) => Err(invalid(format!(
                    "environment variable `{name}` is not valid UTF-8"
                ))),
            }
        },
    );
}

const MUTATING: [&str; 9] = [
    "append",
    "extend",
    "insert",
    "pop",
    "remove",
    "clear",
    "update",
    "setdefault",
    "sort",
];

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidOperation, message.into())
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

fn field(value: &Value, name: &str) -> bool {
    value.get_attr(name).is_ok_and(|flag| flag.is_true())
}

fn to_bool(value: Value) -> bool {
    match value.kind() {
        ValueKind::Bool => value.is_true(),
        ValueKind::Number => {
            f64::try_from(value).is_ok_and(|number| (number - 1.0).abs() < f64::EPSILON)
        }
        ValueKind::String => matches!(
            value.as_str().unwrap_or_default().to_lowercase().as_str(),
            "yes" | "on" | "1" | "true"
        ),
        _ => false,
    }
}

fn comment(value: Value, style: Option<String>, kwargs: Kwargs) -> Result<String, Error> {
    let style = style.unwrap_or_else(|| "plain".to_owned());
    let (beginning, decoration, end) = match style.as_str() {
        "plain" => ("", "# ", ""),
        "erlang" => ("", "% ", ""),
        "c" => ("", "// ", ""),
        "cblock" => ("/*", " * ", " */"),
        "xml" => ("<!--", " - ", "-->"),
        other => return Err(invalid(format!("unknown comment style `{other}`"))),
    };
    let decoration_kw: Option<String> = kwargs.get("decoration")?;
    let pre_post = decoration_kw
        .clone()
        .unwrap_or_else(|| decoration.to_owned());
    let newline: String = kwargs
        .get::<Option<String>>("newline")?
        .unwrap_or_else(|| "\n".to_owned());
    let beginning: String = kwargs
        .get::<Option<String>>("beginning")?
        .unwrap_or_else(|| beginning.to_owned());
    let prefix: String = kwargs
        .get::<Option<String>>("prefix")?
        .unwrap_or_else(|| pre_post.trim_end().to_owned());
    let prefix_count: usize = kwargs.get::<Option<usize>>("prefix_count")?.unwrap_or(1);
    let decoration: String = decoration_kw.unwrap_or_else(|| decoration.to_owned());
    let postfix: String = kwargs
        .get::<Option<String>>("postfix")?
        .unwrap_or_else(|| pre_post.trim_end().to_owned());
    let postfix_count: usize = kwargs.get::<Option<usize>>("postfix_count")?.unwrap_or(1);
    let end: String = kwargs
        .get::<Option<String>>("end")?
        .unwrap_or_else(|| end.to_owned());
    kwargs.assert_all_used()?;
    let body = text(&value);
    let mut out = String::new();
    if !beginning.is_empty() {
        out.push_str(&beginning);
        out.push_str(&newline);
    }
    if !prefix.is_empty() {
        let line = if prefix == newline {
            newline.clone()
        } else {
            format!("{prefix}{newline}")
        };
        out.push_str(&line.repeat(prefix_count));
    }
    let decorated = format!(
        "{decoration}{}",
        body.replace(&newline, &format!("{newline}{decoration}"))
    )
    .replace(
        &format!("{decoration}{newline}"),
        &format!("{}{newline}", decoration.trim_end()),
    );
    out.push_str(&decorated);
    for _ in 0..postfix_count {
        out.push_str(&newline);
        out.push_str(&postfix);
    }
    if !end.is_empty() {
        out.push_str(&newline);
        out.push_str(&end);
    }
    Ok(out)
}

fn b64decode(value: Value) -> Result<String, Error> {
    let cleaned: String = text(&value)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
        .collect();
    let bytes = STANDARD
        .decode(cleaned.as_bytes())
        .map_err(|error| invalid(format!("invalid base64: {error}")))?;
    String::from_utf8(bytes).map_err(|_| invalid("the decoded base64 is not valid UTF-8"))
}

fn b64encode(value: Value) -> String {
    STANDARD.encode(text(&value).as_bytes())
}

fn dict2items(value: Value, kwargs: Kwargs) -> Result<Value, Error> {
    let key_name: String = kwargs
        .get::<Option<String>>("key_name")?
        .unwrap_or_else(|| "key".to_owned());
    let value_name: String = kwargs
        .get::<Option<String>>("value_name")?
        .unwrap_or_else(|| "value".to_owned());
    kwargs.assert_all_used()?;
    if value.kind() != ValueKind::Map {
        return Err(invalid("dict2items needs a map"));
    }
    let mut items = Vec::new();
    for key in value.try_iter()? {
        let item = value.get_item(&key)?;
        items.push(Value::from_pairs([
            (key_name.clone(), key),
            (value_name.clone(), item),
        ]));
    }
    Ok(Value::from(items))
}

fn items2dict(value: Value, kwargs: Kwargs) -> Result<Value, Error> {
    let key_name: String = kwargs
        .get::<Option<String>>("key_name")?
        .unwrap_or_else(|| "key".to_owned());
    let value_name: String = kwargs
        .get::<Option<String>>("value_name")?
        .unwrap_or_else(|| "value".to_owned());
    kwargs.assert_all_used()?;
    let mut pairs = Vec::new();
    for item in value.try_iter()? {
        let key = item.get_attr(&key_name)?;
        let entry = item.get_attr(&value_name)?;
        if key.is_undefined() || entry.is_undefined() {
            return Err(invalid(format!(
                "items2dict needs `{key_name}` and `{value_name}` in every item"
            )));
        }
        pairs.push((text(&key), entry));
    }
    Ok(Value::from_pairs(pairs))
}

fn to_json(value: Value) -> Result<String, Error> {
    let mut out = String::new();
    json(&value, &mut out, None, false, 0)?;
    Ok(out)
}

fn to_nice_json(value: Value, kwargs: Kwargs) -> Result<String, Error> {
    let indent: usize = kwargs.get::<Option<usize>>("indent")?.unwrap_or(4);
    kwargs.assert_all_used()?;
    let mut out = String::new();
    json(&value, &mut out, Some(indent), true, 0)?;
    Ok(out)
}

fn json(
    value: &Value,
    out: &mut String,
    indent: Option<usize>,
    sort: bool,
    depth: usize,
) -> Result<(), Error> {
    let (item_sep, key_sep) = if indent.is_some() {
        (",", ": ")
    } else {
        (", ", ": ")
    };
    let newline = |out: &mut String, level: usize| {
        if let Some(width) = indent {
            out.push('\n');
            out.push_str(&" ".repeat(width.saturating_mul(level)));
        }
    };
    match value.kind() {
        ValueKind::Undefined => return Err(invalid("cannot convert an undefined value to JSON")),
        ValueKind::None => out.push_str("null"),
        ValueKind::Bool => out.push_str(if value.is_true() { "true" } else { "false" }),
        ValueKind::Number => {
            if value.is_integer() {
                out.push_str(&value.to_string());
            } else {
                let number = f64::try_from(value.clone()).unwrap_or(f64::NAN);
                out.push_str(&python_float(number));
            }
        }
        ValueKind::String | ValueKind::Bytes | ValueKind::Plain | ValueKind::Invalid => {
            json_string(&text(value), out);
        }
        ValueKind::Seq | ValueKind::Iterable => {
            let items: Vec<Value> = value.try_iter()?.collect();
            if items.is_empty() {
                out.push_str("[]");
                return Ok(());
            }
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(item_sep);
                }
                newline(out, depth + 1);
                json(item, out, indent, sort, depth + 1)?;
            }
            newline(out, depth);
            out.push(']');
        }
        ValueKind::Map => {
            let mut keys: Vec<Value> = value.try_iter()?.collect();
            if keys.is_empty() {
                out.push_str("{}");
                return Ok(());
            }
            if sort {
                keys.sort_by_key(text);
            }
            out.push('{');
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    out.push_str(item_sep);
                }
                newline(out, depth + 1);
                json_string(&text(key), out);
                out.push_str(key_sep);
                json(&value.get_item(key)?, out, indent, sort, depth + 1)?;
            }
            newline(out, depth);
            out.push('}');
        }
        _ => json_string(&value.to_string(), out),
    }
    Ok(())
}

fn python_float(number: f64) -> String {
    if number.is_nan() {
        return "NaN".to_owned();
    }
    if number.is_infinite() {
        return if number > 0.0 {
            "Infinity"
        } else {
            "-Infinity"
        }
        .to_owned();
    }
    let formatted = format!("{number:?}");
    match formatted.split_once('e') {
        Some((mantissa, exponent)) => {
            let sign = if exponent.starts_with('-') { "-" } else { "+" };
            let digits = exponent.trim_start_matches(['-', '+']);
            format!("{mantissa}e{sign}{digits:0>2}")
        }
        None => formatted,
    }
}

fn json_string(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            c => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
}

fn from_json(value: Value) -> Result<Value, Error> {
    let parsed: serde_json::Value = serde_json::from_str(&text(&value))
        .map_err(|error| invalid(format!("invalid JSON: {error}")))?;
    Ok(from_serde(parsed))
}

fn from_serde(value: serde_json::Value) -> Value {
    match value {
        serde_json::Value::Null => Value::from(()),
        serde_json::Value::Bool(flag) => Value::from(flag),
        serde_json::Value::Number(number) => match number.as_i64() {
            Some(int) => Value::from(int),
            None => Value::from(number.as_f64().unwrap_or(f64::NAN)),
        },
        serde_json::Value::String(text) => Value::from(text),
        serde_json::Value::Array(items) => {
            Value::from(items.into_iter().map(from_serde).collect::<Vec<_>>())
        }
        serde_json::Value::Object(entries) => Value::from_pairs(
            entries
                .into_iter()
                .map(|(key, item)| (key, from_serde(item))),
        ),
    }
}

fn build_regex(pattern: &str, ignorecase: bool, multiline: bool) -> Result<Regex, Error> {
    RegexBuilder::new(pattern)
        .case_insensitive(ignorecase)
        .multi_line(multiline)
        .build()
        .map_err(|error| invalid(format!("invalid regular expression: {error}")))
}

fn expand(template: &str, caps: &Captures<'_>) -> String {
    let mut out = String::new();
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('g') if chars.peek() == Some(&'<') => {
                chars.next();
                let name: String = chars.by_ref().take_while(|c| *c != '>').collect();
                let group = name
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| caps.get(index))
                    .or_else(|| caps.name(&name));
                out.push_str(group.map_or("", |m| m.as_str()));
            }
            Some(digit) if digit.is_ascii_digit() => {
                let mut number = String::from(digit);
                if let Some(next) = chars.peek().copied().filter(char::is_ascii_digit) {
                    number.push(next);
                    chars.next();
                }
                let index = number.parse::<usize>().unwrap_or_default();
                out.push_str(caps.get(index).map_or("", |m| m.as_str()));
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn regex_replace(
    value: Value,
    pattern: Option<String>,
    replacement: Option<String>,
    kwargs: Kwargs,
) -> Result<String, Error> {
    let ignorecase: bool = kwargs.get::<Option<bool>>("ignorecase")?.unwrap_or(false);
    let multiline: bool = kwargs.get::<Option<bool>>("multiline")?.unwrap_or(false);
    let count: usize = kwargs.get::<Option<usize>>("count")?.unwrap_or(0);
    kwargs.assert_all_used()?;
    let regex = build_regex(&pattern.unwrap_or_default(), ignorecase, multiline)?;
    let replacement = replacement.unwrap_or_default();
    Ok(regex
        .replacen(&text(&value), count, |caps: &Captures<'_>| {
            expand(&replacement, caps)
        })
        .into_owned())
}

fn regex_search(
    value: Value,
    pattern: String,
    groups: Rest<String>,
    kwargs: Kwargs,
) -> Result<Value, Error> {
    let ignorecase: bool = kwargs.get::<Option<bool>>("ignorecase")?.unwrap_or(false);
    let multiline: bool = kwargs.get::<Option<bool>>("multiline")?.unwrap_or(false);
    kwargs.assert_all_used()?;
    let regex = build_regex(&pattern, ignorecase, multiline)?;
    let haystack = text(&value);
    let Some(caps) = regex.captures(&haystack) else {
        return Ok(Value::from(()));
    };
    if groups.is_empty() {
        return Ok(Value::from(caps.get(0).map_or("", |m| m.as_str())));
    }
    Ok(Value::from(
        groups
            .iter()
            .map(|group| Value::from(expand(group, &caps)))
            .collect::<Vec<_>>(),
    ))
}

fn regex_findall(value: Value, pattern: String, kwargs: Kwargs) -> Result<Value, Error> {
    let ignorecase: bool = kwargs.get::<Option<bool>>("ignorecase")?.unwrap_or(false);
    let multiline: bool = kwargs.get::<Option<bool>>("multiline")?.unwrap_or(false);
    kwargs.assert_all_used()?;
    let regex = build_regex(&pattern, ignorecase, multiline)?;
    let haystack = text(&value);
    let groups = regex.captures_len() - 1;
    let found = regex.captures_iter(&haystack).map(|caps| {
        let group = |index: usize| Value::from(caps.get(index).map_or("", |m| m.as_str()));
        match groups {
            0 => group(0),
            1 => group(1),
            _ => Value::from((1..=groups).map(group).collect::<Vec<_>>()),
        }
    });
    Ok(Value::from(found.collect::<Vec<_>>()))
}

fn test_regex(value: &Value, pattern: &str, kwargs: &Kwargs, anchor: bool) -> Result<bool, Error> {
    let ignorecase: bool = kwargs.get::<Option<bool>>("ignorecase")?.unwrap_or(false);
    let multiline: bool = kwargs.get::<Option<bool>>("multiline")?.unwrap_or(false);
    let pattern = if anchor {
        format!("\\A(?:{pattern})")
    } else {
        pattern.to_owned()
    };
    Ok(build_regex(&pattern, ignorecase, multiline)?.is_match(&text(value)))
}

fn search(value: Value, pattern: String, kwargs: Kwargs) -> Result<bool, Error> {
    let found = test_regex(&value, &pattern, &kwargs, false)?;
    kwargs.assert_all_used()?;
    Ok(found)
}

fn matches(value: Value, pattern: String, kwargs: Kwargs) -> Result<bool, Error> {
    let found = test_regex(&value, &pattern, &kwargs, true)?;
    kwargs.assert_all_used()?;
    Ok(found)
}

fn regex_test(value: Value, pattern: String, kwargs: Kwargs) -> Result<bool, Error> {
    let kind: String = kwargs
        .get::<Option<String>>("match_type")?
        .unwrap_or_else(|| "search".to_owned());
    let found = test_regex(&value, &pattern, &kwargs, kind == "match")?;
    kwargs.assert_all_used()?;
    Ok(found)
}

fn subelements(value: Value, path: Value, kwargs: Kwargs) -> Result<Value, Error> {
    let skip_missing: bool = kwargs.get::<Option<bool>>("skip_missing")?.unwrap_or(false);
    kwargs.assert_all_used()?;
    let elements: Vec<Value> = match value.kind() {
        ValueKind::Map => {
            let mut out = Vec::new();
            for key in value.try_iter()? {
                out.push(value.get_item(&key)?);
            }
            out
        }
        ValueKind::Seq | ValueKind::Iterable => value.try_iter()?.collect(),
        _ => return Err(invalid("subelements needs a list or a map")),
    };
    let keys: Vec<String> = match path.kind() {
        ValueKind::Seq => path.try_iter()?.map(|key| text(&key)).collect(),
        _ => text(&path).split('.').map(str::to_owned).collect(),
    };
    let mut results = Vec::new();
    for element in elements {
        let mut current = element.clone();
        let mut skip = false;
        for key in &keys {
            let next = current.get_attr(key)?;
            if next.is_undefined() {
                if skip_missing {
                    skip = true;
                    break;
                }
                return Err(invalid(format!("could not find `{key}` in an item")));
            }
            current = next;
        }
        if skip {
            continue;
        }
        if current.kind() != ValueKind::Seq {
            return Err(invalid(format!(
                "`{}` should point to a list",
                keys.join(".")
            )));
        }
        for item in current.try_iter()? {
            results.push(Value::from(vec![element.clone(), item]));
        }
    }
    Ok(Value::from(results))
}

fn flatten(value: Value, levels: Option<i64>, kwargs: Kwargs) -> Result<Value, Error> {
    let levels = match levels {
        Some(levels) => Some(levels),
        None => kwargs.get("levels")?,
    };
    let skip_nulls: bool = kwargs.get::<Option<bool>>("skip_nulls")?.unwrap_or(true);
    kwargs.assert_all_used()?;
    let mut out = Vec::new();
    flatten_into(&value, levels, skip_nulls, &mut out)?;
    Ok(Value::from(out))
}

fn flatten_into(
    value: &Value,
    levels: Option<i64>,
    skip_nulls: bool,
    out: &mut Vec<Value>,
) -> Result<(), Error> {
    for item in value.try_iter()? {
        let null = item.is_none() || matches!(item.as_str(), Some("None" | "null"));
        if skip_nulls && null {
            continue;
        }
        if item.kind() == ValueKind::Seq {
            match levels {
                None => flatten_into(&item, None, skip_nulls, out)?,
                Some(level) if level >= 1 => flatten_into(&item, Some(level - 1), skip_nulls, out)?,
                Some(_) => out.push(item),
            }
        } else {
            out.push(item);
        }
    }
    Ok(())
}

fn basename(value: Value) -> String {
    let path = text(&value);
    path.rsplit('/').next().unwrap_or_default().to_owned()
}

fn dirname(value: Value) -> String {
    let path = text(&value);
    match path.rfind('/') {
        None => String::new(),
        Some(index) => {
            let head = path.get(..=index).unwrap_or_default();
            if head.chars().all(|c| c == '/') {
                head.to_owned()
            } else {
                head.trim_end_matches('/').to_owned()
            }
        }
    }
}

fn system_seed() -> u64 {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| u64::try_from(time.as_nanos()).unwrap_or(u64::MAX)),
    );
    hasher.finish()
}

fn password_hash(
    value: Value,
    kind: Option<String>,
    salt: Option<Value>,
    kwargs: Kwargs,
) -> Result<String, Error> {
    let rounds: Option<u32> = kwargs.get("rounds")?;
    kwargs.assert_all_used()?;
    let salt = match salt.filter(|salt| !salt.is_none() && !salt.is_undefined()) {
        Some(salt) => text(&salt),
        None => {
            let alphabet = crypt::salt_alphabet();
            let mut random =
                PyRandom::from_int_seed(i64::from_ne_bytes(system_seed().to_ne_bytes()));
            (0..16)
                .map(|_| {
                    let index = usize::try_from(random.below(64)).unwrap_or_default();
                    char::from(alphabet.get(index).copied().unwrap_or(b'.'))
                })
                .collect()
        }
    };
    crypt::hash(
        &kind.unwrap_or_else(|| "sha512".to_owned()),
        &text(&value),
        &salt,
        rounds,
    )
    .map_err(invalid)
}

fn random(
    value: Value,
    start: Option<i64>,
    step: Option<i64>,
    kwargs: Kwargs,
) -> Result<Value, Error> {
    let seed: Option<Value> = kwargs.get("seed")?;
    let start = match start {
        Some(start) => Some(start),
        None => kwargs.get("start")?,
    };
    let step = match step {
        Some(step) => Some(step),
        None => kwargs.get("step")?,
    };
    kwargs.assert_all_used()?;
    let mut generator = match seed.filter(|seed| !seed.is_none()) {
        Some(seed) if seed.is_integer() => {
            PyRandom::from_int_seed(i64::try_from(seed).unwrap_or_default())
        }
        Some(seed) => PyRandom::from_str_seed(&text(&seed)),
        None => PyRandom::from_int_seed(i64::from_ne_bytes(system_seed().to_ne_bytes())),
    };
    if value.is_integer() {
        let end = i64::try_from(value)?;
        let start = start.filter(|start| *start != 0).unwrap_or(0);
        let step = step.filter(|step| *step != 0).unwrap_or(1);
        let width = end.saturating_sub(start);
        let count = if step == 1 {
            width
        } else if step > 0 {
            (width + step - 1) / step
        } else {
            (width + step + 1) / step
        };
        if count <= 0 {
            return Err(invalid("empty range for random"));
        }
        let pick = generator.below(u64::try_from(count).unwrap_or_default());
        let pick = i64::try_from(pick).unwrap_or_default();
        return Ok(Value::from(start + step * pick));
    }
    if start.is_some() || step.is_some() {
        return Err(invalid("start and step only work with an integer"));
    }
    let items: Vec<Value> = value.try_iter()?.collect();
    if items.is_empty() {
        return Err(invalid("cannot pick from an empty list"));
    }
    let len = u64::try_from(items.len()).unwrap_or_default();
    let index = usize::try_from(generator.below(len)).unwrap_or_default();
    Ok(items.get(index).cloned().unwrap_or_default())
}

fn ternary(value: Value, yes: Value, no: Value, none: Option<Value>) -> Value {
    match none {
        Some(none) if value.is_none() => none,
        _ if value.is_true() => yes,
        _ => no,
    }
}

fn combine(first: Value, rest: Rest<Value>, kwargs: Kwargs) -> Result<Value, Error> {
    let recursive: bool = kwargs.get::<Option<bool>>("recursive")?.unwrap_or(false);
    let list_merge: String = kwargs
        .get::<Option<String>>("list_merge")?
        .unwrap_or_else(|| "replace".to_owned());
    kwargs.assert_all_used()?;
    let mut result = first;
    for other in rest.iter() {
        result = merge(&result, other, recursive, &list_merge)?;
    }
    Ok(result)
}

fn merge(base: &Value, other: &Value, recursive: bool, list_merge: &str) -> Result<Value, Error> {
    if base.kind() != ValueKind::Map || other.kind() != ValueKind::Map {
        return Err(invalid("combine needs maps"));
    }
    let mut pairs: Vec<(Value, Value)> = Vec::new();
    for key in base.try_iter()? {
        let item = base.get_item(&key)?;
        pairs.push((key, item));
    }
    for key in other.try_iter()? {
        let incoming = other.get_item(&key)?;
        let position = pairs.iter().position(|(existing, _)| *existing == key);
        let merged = match position.and_then(|index| pairs.get(index)) {
            Some((_, current))
                if recursive
                    && current.kind() == ValueKind::Map
                    && incoming.kind() == ValueKind::Map =>
            {
                merge(current, &incoming, recursive, list_merge)?
            }
            Some((_, current))
                if current.kind() == ValueKind::Seq && incoming.kind() == ValueKind::Seq =>
            {
                let old: Vec<Value> = current.try_iter()?.collect();
                let new: Vec<Value> = incoming.try_iter()?.collect();
                match list_merge {
                    "replace" => incoming.clone(),
                    "keep" => current.clone(),
                    "append" => Value::from(old.into_iter().chain(new).collect::<Vec<_>>()),
                    "prepend" => Value::from(new.into_iter().chain(old).collect::<Vec<_>>()),
                    other => return Err(invalid(format!("unknown list_merge `{other}`"))),
                }
            }
            _ => incoming.clone(),
        };
        match position.and_then(|index| pairs.get_mut(index)) {
            Some(slot) => slot.1 = merged,
            None => pairs.push((key, merged)),
        }
    }
    Ok(Value::from_pairs(pairs))
}

fn mandatory(value: Value, message: Option<String>) -> Result<Value, Error> {
    if value.is_undefined() {
        return Err(Error::new(
            ErrorKind::UndefinedError,
            message.unwrap_or_else(|| "a mandatory value is undefined".to_owned()),
        ));
    }
    Ok(value)
}

fn quote(value: Value) -> String {
    let text = text(&value);
    if text.is_empty() {
        return "''".to_owned();
    }
    if text
        .chars()
        .all(|c| c.is_alphanumeric() || "_@%+=:,./-".contains(c))
    {
        return text;
    }
    format!("'{}'", text.replace('\'', "'\"'\"'"))
}

fn url_quote(text: &str, query: bool) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"_.-~".contains(&byte) || (!query && byte == b'/') {
            out.push(char::from(byte));
        } else if query && byte == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn urlencode(value: Value) -> Result<String, Error> {
    let pairs: Vec<(Value, Value)> = match value.kind() {
        ValueKind::Map => {
            let mut pairs = Vec::new();
            for key in value.try_iter()? {
                let item = value.get_item(&key)?;
                pairs.push((key, item));
            }
            pairs
        }
        ValueKind::Seq => {
            let mut pairs = Vec::new();
            for item in value.try_iter()? {
                pairs.push((item.get_item_by_index(0)?, item.get_item_by_index(1)?));
            }
            pairs
        }
        _ => return Ok(url_quote(&text(&value), false)),
    };
    Ok(pairs
        .iter()
        .map(|(key, item)| {
            format!(
                "{}={}",
                url_quote(&text(key), true),
                url_quote(&text(item), true)
            )
        })
        .collect::<Vec<_>>()
        .join("&"))
}

fn to_int(value: Value, default: Option<Value>, kwargs: Kwargs) -> Result<Value, Error> {
    let default = match default {
        Some(default) => Some(default),
        None => kwargs.get("default")?,
    };
    let base: u32 = kwargs.get::<Option<u32>>("base")?.unwrap_or(10);
    kwargs.assert_all_used()?;
    let parsed = match value.kind() {
        ValueKind::Bool => Some(i64::from(value.is_true())),
        ValueKind::Number if value.is_integer() => i64::try_from(value.clone()).ok(),
        ValueKind::Number => f64::try_from(value.clone()).ok().and_then(truncate),
        ValueKind::String => {
            let raw = value.as_str().unwrap_or_default().trim().replace('_', "");
            let digits = match base {
                16 => raw.trim_start_matches("0x").trim_start_matches("0X"),
                8 => raw.trim_start_matches("0o").trim_start_matches("0O"),
                2 => raw.trim_start_matches("0b").trim_start_matches("0B"),
                _ => raw.as_str(),
            };
            i64::from_str_radix(digits, base).ok().or_else(|| {
                (base == 10)
                    .then(|| raw.parse::<f64>().ok().and_then(truncate))
                    .flatten()
            })
        }
        _ => None,
    };
    match (parsed, default) {
        (Some(number), _) => Ok(Value::from(number)),
        (None, Some(default)) => Ok(default),
        (None, None) => Err(invalid(format!(
            "cannot convert `{value}` to an integer; pass a default to int() to allow this"
        ))),
    }
}

fn truncate(number: f64) -> Option<i64> {
    let truncated = number.trunc();
    if truncated.is_finite() && truncated.abs() < 9.2e18 {
        format!("{truncated:.0}").parse().ok()
    } else {
        None
    }
}

fn yaml_origin(filter: &str) -> ember_model::Origin {
    ember_model::Origin {
        file: Arc::from(filter),
        line: 1,
        column: 1,
    }
}

fn to_yaml(value: Value) -> Result<String, Error> {
    let origin = yaml_origin("to_yaml");
    let plain = crate::from_jinja(&value, &origin).map_err(|error| invalid(error.message))?;
    Ok(ember_yaml::write::document(&ember_model::Node {
        value: plain,
        tag: None,
        origin,
    }))
}

fn from_yaml(value: Value) -> Result<Value, Error> {
    let Some(source) = value.as_str() else {
        return Err(invalid("`from_yaml` needs text"));
    };
    let node = ember_yaml::load(source, "from_yaml").map_err(|error| invalid(error.to_string()))?;
    if tagged(&node) {
        return Err(invalid(
            "`from_yaml` does not read tags such as `!encrypted`",
        ));
    }
    Ok(crate::to_jinja(&node.value))
}

fn tagged(node: &ember_model::Node) -> bool {
    node.tag.is_some()
        || match &node.value {
            ember_model::Value::List(items) => items.iter().any(tagged),
            ember_model::Value::Map(entries) => entries.values().any(tagged),
            _ => false,
        }
}

fn hash(value: Value, algorithm: Option<String>) -> Result<String, Error> {
    digest(&value, algorithm.as_deref().unwrap_or("sha1"))
}

fn digest(value: &Value, algorithm: &str) -> Result<String, Error> {
    use sha2::Digest;
    let data = text(value);
    let bytes: Vec<u8> = match algorithm {
        "md5" => md5::Md5::digest(&data).to_vec(),
        "sha1" => sha1::Sha1::digest(&data).to_vec(),
        "sha256" => sha2::Sha256::digest(&data).to_vec(),
        "sha512" => sha2::Sha512::digest(&data).to_vec(),
        other => {
            return Err(invalid(format!(
                "unknown hash `{other}`; use md5, sha1, sha256 or sha512"
            )));
        }
    };
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[derive(Clone, Copy)]
enum Sets {
    Union,
    Intersect,
    Difference,
    Symmetric,
}

fn combined(a: &Value, b: &Value, kind: Sets) -> Result<Value, Error> {
    let a: Vec<Value> = a.try_iter()?.collect();
    let b: Vec<Value> = b.try_iter()?.collect();
    let candidates: Vec<&Value> = match kind {
        Sets::Union => a.iter().chain(&b).collect(),
        Sets::Intersect => a.iter().filter(|item| b.contains(item)).collect(),
        Sets::Difference => a.iter().filter(|item| !b.contains(item)).collect(),
        Sets::Symmetric => a
            .iter()
            .filter(|item| !b.contains(item))
            .chain(b.iter().filter(|item| !a.contains(item)))
            .collect(),
    };
    let mut out: Vec<Value> = Vec::new();
    for item in candidates {
        if !out.contains(item) {
            out.push(item.clone());
        }
    }
    Ok(Value::from(out))
}

fn json_query(value: Value, expression: String) -> Result<Value, Error> {
    let query = jmespath::compile(&expression).map_err(|error| {
        let reason = error.reason.to_string();
        let hint = if reason.contains("literal JSON") {
            "; a literal in backticks is JSON, so text needs quotes: `\"admin\"`, or use 'admin'"
        } else {
            ""
        };
        invalid(format!(
            "`{expression}` is not a valid query: {reason}{hint}"
        ))
    })?;
    let data: serde_json::Value =
        serde_json::from_str(&to_json(value)?).map_err(|error| invalid(error.to_string()))?;
    let found = query
        .search(data)
        .map_err(|error| invalid(format!("`{expression}` failed: {}", error.reason)))?;
    let found = serde_json::to_value(&*found).map_err(|error| invalid(error.to_string()))?;
    Ok(from_serde(found))
}
