use std::collections::BTreeMap;
use std::sync::Arc;

use ember_model::Value;

use crate::capability::{Capabilities, Pattern};
use crate::kind::{Arg, Kind, Need};
use crate::{Manifest, Module};

const OPEN: &str = "<!-- ember:";
const CLOSE: &str = "<!-- /ember -->";

pub fn missing(manifest: &Manifest) -> Vec<String> {
    let mut found = Vec::new();
    if manifest.description.is_none() {
        found.push("the package".to_owned());
    }
    for (name, module) in &manifest.modules {
        if module.description.is_none() {
            found.push(format!("module `{name}`"));
        }
        for (arg, spec) in &module.args {
            if spec.description.is_none() {
                found.push(format!("argument `{arg}` of `{name}`"));
            }
        }
        for (field, spec) in &module.result {
            if spec.description.is_none() {
                found.push(format!("result field `{field}` of `{name}`"));
            }
        }
    }
    found
}

pub fn kind(kind: &Kind) -> String {
    match kind {
        Kind::Text => "text".to_owned(),
        Kind::Int => "int".to_owned(),
        Kind::Float => "float".to_owned(),
        Kind::Bool => "bool".to_owned(),
        Kind::Path => "path".to_owned(),
        Kind::Any => "any".to_owned(),
        Kind::Choice(values) => values
            .iter()
            .map(|value| format!("`{value}`"))
            .collect::<Vec<_>>()
            .join(", "),
        Kind::List(item) => format!("list of {}", self::kind(item)),
        Kind::Dict(item) => format!("map of {}", self::kind(item)),
        Kind::Fields(_) => "map".to_owned(),
    }
}

fn compact(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Int(number) => number.to_string(),
        Value::Float(number) => number.to_string(),
        Value::Str(text) => text.clone(),
        Value::List(items) => format!(
            "[{}]",
            items
                .iter()
                .map(|item| compact(&item.value))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Map(entries) => format!(
            "{{{}}}",
            entries
                .iter()
                .map(|(key, item)| format!("{key}: {}", compact(&item.value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn cell(text: &str) -> String {
    text.replace('|', "\\|").replace('\n', " ")
}

pub fn args_table(args: &[(String, Arg)]) -> String {
    table("Argument", args)
}

fn table(label: &str, args: &[(String, Arg)]) -> String {
    let mut out = format!("| {label} | Type | Default | |\n|---|---|---|---|\n");
    for (name, spec) in args {
        let default = match &spec.need {
            Need::Required => "required".to_owned(),
            Need::Optional => String::new(),
            Need::Default(node) => format!("`{}`", compact(&node.value)),
        };
        let mut shown = kind(&spec.kind);
        if spec.secret {
            shown.push_str(", secret");
        }
        out.push_str(&format!(
            "| `{name}` | {} | {} | {} |\n",
            cell(&shown),
            cell(&default),
            cell(spec.description.as_deref().unwrap_or_default())
        ));
    }
    out
}

pub fn result_table(result: &[(String, Arg)]) -> String {
    let mut out = String::from("| Field | Type | |\n|---|---|---|\n");
    for (name, spec) in result {
        out.push_str(&format!(
            "| `{name}` | {} | {} |\n",
            cell(&kind(&spec.kind)),
            cell(spec.description.as_deref().unwrap_or_default())
        ));
    }
    out
}

pub fn capabilities_table<'a>(all: impl IntoIterator<Item = &'a Capabilities>) -> String {
    let mut rows: Vec<(&str, Vec<String>)> = Vec::new();
    let mut add = |label: &'static str, items: Vec<String>| {
        let at = match rows.iter().position(|(found, _)| *found == label) {
            Some(at) => at,
            None => {
                rows.push((label, Vec::new()));
                rows.len() - 1
            }
        };
        if let Some((_, list)) = rows.get_mut(at) {
            for item in items {
                if !list.contains(&item) {
                    list.push(item);
                }
            }
        }
    };
    let paths = |patterns: &[Pattern]| patterns.iter().map(ToString::to_string).collect::<Vec<_>>();
    let commands = |commands: &[Vec<Pattern>]| {
        commands
            .iter()
            .map(|words| {
                words
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
    };
    for found in all {
        add("read", paths(&found.read));
        add("write", paths(&found.write));
        add("run", commands(&found.run));
        add("run in check mode", commands(&found.run_while_checking));
        add("api", paths(&found.api));
        add("connect", paths(&found.connect));
    }
    let mut out = String::from("| | |\n|---|---|\n");
    for (label, items) in rows.iter().filter(|(_, items)| !items.is_empty()) {
        let shown: Vec<String> = items
            .iter()
            .map(|item| format!("`{}`", cell(item)))
            .collect();
        out.push_str(&format!("| {label} | {} |\n", shown.join(", ")));
    }
    out
}

type Modules = BTreeMap<String, Arc<Module>>;

fn module<'a>(modules: &'a Modules, name: &str) -> Result<&'a Module, String> {
    modules
        .get(name)
        .map(AsRef::as_ref)
        .ok_or_else(|| format!("the page names module `{name}`, which is not declared"))
}

fn section(modules: &Modules, marker: &str) -> Result<(String, Option<String>), String> {
    let mut words = marker.split_whitespace();
    let what = words.next().unwrap_or_default();
    let target = words.next();
    match (what, target) {
        ("args", Some(name)) => Ok((
            args_table(&module(modules, name)?.args),
            Some(name.to_owned()),
        )),
        ("keywords", Some(name)) => Ok((table("Keyword", &module(modules, name)?.args), None)),
        ("result", Some(name)) => Ok((result_table(&module(modules, name)?.result), None)),
        ("capabilities", Some(name)) => Ok((
            capabilities_table([&module(modules, name)?.capabilities]),
            None,
        )),
        ("capabilities", None) => Ok((
            capabilities_table(modules.values().map(|found| &found.capabilities)),
            None,
        )),
        _ => Err(format!("`{OPEN}{marker} -->` is not a section Ember knows")),
    }
}

pub fn fill(page: &str, modules: &Modules) -> Result<(String, Vec<String>), String> {
    let mut out = String::new();
    let mut described = Vec::new();
    let mut lines = page.lines();
    while let Some(line) = lines.next() {
        out.push_str(line);
        out.push('\n');
        let Some(marker) = line
            .trim()
            .strip_prefix(OPEN)
            .and_then(|rest| rest.strip_suffix("-->"))
            .map(str::trim)
        else {
            continue;
        };
        if !lines.any(|next| next.trim() == CLOSE) {
            return Err(format!("`{OPEN}{marker} -->` has no `{CLOSE}` after it"));
        }
        let (table, name) = section(modules, marker)?;
        out.push_str(&table);
        out.push_str(CLOSE);
        out.push('\n');
        described.extend(name);
    }
    Ok((out, described))
}

pub fn update(readme: &str, manifest: &Manifest) -> Result<String, String> {
    let (out, described) = fill(readme, &manifest.modules)?;
    for (name, module) in &manifest.modules {
        if !module.args.is_empty() && !described.contains(name) {
            return Err(format!(
                "the README has no arguments of `{name}`: add `{OPEN}args {name} -->` and `{CLOSE}` where they go"
            ));
        }
    }
    Ok(out)
}
