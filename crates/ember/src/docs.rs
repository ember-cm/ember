use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::CommandFactory;
use ember_model::Shape;
use ember_package::Module;

use crate::{Cli, plan};

const WRITE: &str = "EMBER_WRITE_DOCS";
const MODULES: &str = "pages/reference/modules";
const PACKAGES: &str = "pages/packages";

fn docs() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs")
}

fn specs() -> BTreeMap<String, Arc<Module>> {
    spec_file("modules.yml")
}

fn spec_file(name: &str) -> BTreeMap<String, Arc<Module>> {
    let path = docs().join(name);
    let text = std::fs::read_to_string(&path).unwrap();
    let node = ember_yaml::load(&text, &format!("docs/{name}")).unwrap();
    ember_package::modules(&node).unwrap_or_else(|errors| {
        let shown: Vec<String> = errors.iter().map(ToString::to_string).collect();
        panic!("{}", shown.join("\n"))
    })
}

fn builtin() -> BTreeSet<&'static str> {
    ember_modules::AVAILABLE
        .iter()
        .chain(plan::CONTROLLER)
        .copied()
        .collect()
}

fn code_arguments(name: &str) -> Option<Vec<&'static str>> {
    ember_modules::arguments(name).or_else(|| {
        plan::ACTIONS
            .contains(&name)
            .then(|| plan::action_arguments(name).to_vec())
    })
}

fn names(shape: Shape) -> Vec<String> {
    match shape {
        Shape::Map(fields) => fields.into_iter().map(|(name, _)| name).collect(),
        _ => Vec::new(),
    }
}

fn code_result(name: &str) -> Option<BTreeSet<String>> {
    if !ember_modules::AVAILABLE.contains(&name) {
        return None;
    }
    let common = names(ember_modules::external_shape(Vec::new()));
    Some(
        names(ember_modules::shape(name))
            .into_iter()
            .filter(|field| !common.contains(field))
            .collect(),
    )
}

fn cli() -> String {
    let mut command = Cli::command();
    command.build();
    let mut out = String::from(
        "# Command line\n\n<!-- Generated from the command line definition; edit crates/ember/src/main.rs. -->\n\n",
    );
    out.push_str("Options for every command:\n\n");
    out.push_str(&options(&command, true));
    for sub in shown(&command) {
        section(&mut out, sub, &["ember"], 2);
    }
    out
}

fn shown(command: &clap::Command) -> Vec<&clap::Command> {
    command
        .get_subcommands()
        .filter(|sub| sub.get_name() != "help")
        .collect()
}

fn section(out: &mut String, command: &clap::Command, parents: &[&str], level: usize) {
    let mut path = parents.to_vec();
    path.push(command.get_name());
    out.push_str(&format!("{} `{}`\n\n", "#".repeat(level), path.join(" ")));
    if let Some(about) = command.get_about() {
        out.push_str(&format!("{about}.\n\n"));
    }
    let children = shown(command);
    if children.is_empty() {
        let mut usage = command.clone().bin_name(path.join(" "));
        out.push_str(&format!(
            "```\n{}\n```\n\n",
            usage
                .render_usage()
                .to_string()
                .trim_start_matches("Usage: ")
        ));
    }
    out.push_str(&options(command, false));
    for child in children {
        section(out, child, &path, level + 1);
    }
}

fn options(command: &clap::Command, root: bool) -> String {
    let rows: Vec<String> = command
        .get_arguments()
        .filter(|arg| !arg.is_hide_set() && !matches!(arg.get_id().as_str(), "help" | "version"))
        .filter(|arg| root || !arg.is_global_set())
        .map(|arg| {
            let value = arg
                .get_value_names()
                .and_then(|names| names.first())
                .map_or_else(|| arg.get_id().as_str().to_uppercase(), ToString::to_string);
            let takes_value = arg.get_action().takes_values();
            let shown = match (arg.get_long(), arg.get_short()) {
                _ if arg.is_positional() => format!("`<{value}>`"),
                (Some(long), Some(short)) if takes_value => {
                    format!("`-{short}`, `--{long} <{value}>`")
                }
                (Some(long), Some(short)) => format!("`-{short}`, `--{long}`"),
                (Some(long), None) if takes_value => format!("`--{long} <{value}>`"),
                (Some(long), None) => format!("`--{long}`"),
                (None, _) => format!("`<{value}>`"),
            };
            let defaults: Vec<String> = arg
                .get_default_values()
                .iter()
                .map(|found| format!("`{}`", found.to_string_lossy()))
                .collect();
            let mut help = arg
                .get_help()
                .map(ToString::to_string)
                .unwrap_or_else(|| panic!("`{}` has no help text", arg.get_id()));
            if !defaults.is_empty() && takes_value {
                help.push_str(&format!(" (default {})", defaults.join(", ")));
            }
            format!("| {shown} | {} |", help.trim().replace('|', "\\|"))
        })
        .collect();
    if rows.is_empty() {
        return String::new();
    }
    format!("| | |\n|---|---|\n{}\n\n", rows.join("\n"))
}

fn module_index(specs: &BTreeMap<String, Arc<Module>>) -> String {
    let mut out = String::from(
        "# Built-in modules\n\n<!-- Generated from docs/modules.yml. -->\n\nThese modules come with Ember and need no package.\n\n| Module | |\n|---|---|\n",
    );
    for (name, spec) in specs {
        out.push_str(&format!(
            "| [`{name}`]({name}.md) | {} |\n",
            spec.description.as_deref().unwrap_or_default()
        ));
    }
    out
}

fn package_pages(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut pages = BTreeMap::new();
    let mut index = String::from(
        "# Packages\n\n<!-- Generated from modules/*/module.yml. -->\n\nPackages add modules that Ember does not include. Each lives in `modules/` of the Ember repository and is released on its own.\n\n| Package | Version | |\n|---|---|---|\n",
    );
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root.join("modules"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|dir| dir.join("module.yml").is_file())
        .collect();
    dirs.sort();
    for dir in dirs {
        let manifest = ember_package::load(&dir, &dir).unwrap_or_else(|errors| {
            panic!("{}", errors[0]);
        });
        let readme = std::fs::read_to_string(dir.join("README.md")).unwrap();
        index.push_str(&format!(
            "| [`{0}`]({0}.md) | {1} | {2} |\n",
            manifest.package,
            manifest.version,
            manifest.description.as_deref().unwrap_or_default()
        ));
        pages.insert(
            PathBuf::from(PACKAGES).join(format!("{}.md", manifest.package)),
            readme,
        );
    }
    pages.insert(PathBuf::from(PACKAGES).join("index.md"), index);
    pages
}

fn nav(config: &str, lists: &BTreeMap<&str, Vec<(String, String)>>) -> String {
    let mut out = String::new();
    let mut lines = config.lines();
    while let Some(line) = lines.next() {
        out.push_str(line);
        out.push('\n');
        let Some(name) = line.trim().strip_prefix("# ember:") else {
            continue;
        };
        let entries = lists
            .get(name)
            .unwrap_or_else(|| panic!("docs/mkdocs.yml: no list `{name}`"));
        let indent = &line[..line.len() - line.trim_start().len()];
        for (title, page) in entries {
            out.push_str(&format!("{indent}- {title}: {page}\n"));
        }
        assert!(
            lines.any(|next| next.trim() == "# /ember"),
            "docs/mkdocs.yml: `# ember:{name}` has no `# /ember`"
        );
        out.push_str(&format!("{indent}# /ember\n"));
    }
    out
}

fn generated() -> BTreeMap<PathBuf, String> {
    let specs = specs();
    let mut pages = BTreeMap::new();
    let keywords = PathBuf::from("pages/reference/keywords.md");
    let page = std::fs::read_to_string(docs().join(&keywords)).unwrap();
    let (filled, _) = ember_package::docs::fill(&page, &spec_file("keywords.yml"))
        .unwrap_or_else(|message| panic!("docs/{}: {message}", keywords.display()));
    pages.insert(keywords, filled);
    for name in specs.keys() {
        let relative = PathBuf::from(MODULES).join(format!("{name}.md"));
        let page = std::fs::read_to_string(docs().join(&relative))
            .unwrap_or_else(|error| panic!("docs/{}: {error}", relative.display()));
        let (filled, described) = ember_package::docs::fill(&page, &specs)
            .unwrap_or_else(|message| panic!("docs/{}: {message}", relative.display()));
        let has_args = specs.get(name).is_some_and(|spec| !spec.args.is_empty());
        assert!(
            !has_args || described.contains(name),
            "docs/{} has no `<!-- ember:args {name} -->`",
            relative.display()
        );
        pages.insert(relative, filled);
    }
    pages.insert(
        PathBuf::from(MODULES).join("index.md"),
        module_index(&specs),
    );
    pages.insert(PathBuf::from("pages/reference/cli.md"), cli());
    pages.extend(package_pages(&docs().join("..")));
    let definitions = schema::definitions(&specs, &spec_file("keywords.yml"));
    pages.insert(
        PathBuf::from("pages/schema/playbook.json"),
        schema::document("Ember playbook", "play", &definitions),
    );
    pages.insert(
        PathBuf::from("pages/schema/tasks.json"),
        schema::document("Ember task file", "task", &definitions),
    );
    let entries = |prefix: &str| -> Vec<(String, String)> {
        pages
            .keys()
            .filter(|path| path.starts_with(prefix) && !path.ends_with("index.md"))
            .filter_map(|path| path.file_stem()?.to_str().map(str::to_owned))
            .map(|name| {
                (
                    name.clone(),
                    format!("{}/{name}.md", &prefix["pages/".len()..]),
                )
            })
            .collect()
    };
    let lists = BTreeMap::from([
        ("modules", entries(MODULES)),
        ("packages", entries(PACKAGES)),
    ]);
    let config = std::fs::read_to_string(docs().join("mkdocs.yml")).unwrap();
    pages.insert(PathBuf::from("mkdocs.yml"), nav(&config, &lists));
    pages
}

#[test]
fn module_specs_match_the_code() {
    let specs = specs();
    let documented: BTreeSet<&str> = specs.keys().map(String::as_str).collect();
    let known = builtin();
    let missing: Vec<&&str> = known.difference(&documented).collect();
    let extra: Vec<&&str> = documented.difference(&known).collect();
    assert!(missing.is_empty(), "docs/modules.yml lacks {missing:?}");
    assert!(extra.is_empty(), "docs/modules.yml has unknown {extra:?}");
    let mut problems = Vec::new();
    for (name, spec) in &specs {
        if spec.description.is_none() {
            problems.push(format!("`{name}` has no description"));
        }
        if spec.capabilities != ember_package::Capabilities::default() {
            problems.push(format!("`{name}` is built in and takes no capabilities"));
        }
        for (field, arg) in spec.args.iter().chain(&spec.result) {
            if arg.description.is_none() {
                problems.push(format!("`{name}.{field}` has no description"));
            }
        }
        let args: BTreeSet<&str> = spec.args.iter().map(|(arg, _)| arg.as_str()).collect();
        if let Some(code) = code_arguments(name) {
            let code: BTreeSet<&str> = code.into_iter().collect();
            if args != code {
                problems.push(format!(
                    "`{name}` takes {code:?} in the code, and docs/modules.yml lists {args:?}"
                ));
            }
        }
        let result: BTreeSet<String> = spec.result.iter().map(|(field, _)| field.clone()).collect();
        if let Some(code) = code_result(name)
            && result != code
        {
            problems.push(format!(
                "`{name}` returns {code:?} in the code, and docs/modules.yml lists {result:?}"
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn keyword_specs_match_the_code() {
    use ember_playbook::keys;
    let specs = spec_file("keywords.yml");
    let not_yet = ["needs", "strategy"];
    let mut problems = Vec::new();
    for (group, code) in [
        ("play", keys::PLAY),
        ("task", keys::COMMON),
        ("module", keys::MODULE_TASK),
        ("block", keys::BLOCK),
        ("handler", keys::HANDLER),
        ("import", keys::IMPORT),
        ("role", keys::ROLE_ENTRY),
    ] {
        let Some(spec) = specs.get(group) else {
            problems.push(format!("docs/keywords.yml lacks `{group}`"));
            continue;
        };
        let documented: BTreeSet<&str> = spec.args.iter().map(|(key, _)| key.as_str()).collect();
        let code: BTreeSet<&str> = code
            .iter()
            .copied()
            .filter(|key| !not_yet.contains(key))
            .collect();
        if documented != code {
            problems.push(format!(
                "`{group}` takes {code:?} in the code, and docs/keywords.yml lists {documented:?}"
            ));
        }
        for (key, arg) in &spec.args {
            if arg.description.is_none() {
                problems.push(format!("`{group}.{key}` has no description"));
            }
        }
    }
    assert_eq!(specs.len(), 7, "docs/keywords.yml has unknown groups");
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn generated_docs_are_current() {
    let writing = std::env::var_os(WRITE).is_some();
    let mut stale = Vec::new();
    for (relative, content) in generated() {
        let path = docs().join(&relative);
        if std::fs::read_to_string(&path).ok().as_deref() == Some(content.as_str()) {
            continue;
        }
        if writing {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, content).unwrap();
        } else {
            stale.push(format!("docs/{}", relative.display()));
        }
    }
    assert!(
        stale.is_empty(),
        "out of date: {}\nrun `{WRITE}=1 cargo test -p ember docs`",
        stale.join(", ")
    );
}

mod schema {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use ember_package::{Arg, Kind, Module, Need};
    use serde_json::{Map, Value, json};

    const FREE_FORM: &[&str] = &["command", "shell", "include_vars"];
    const EXTERNAL: &str = "^[a-z_][a-z0-9_]*\\.[a-z_][a-z0-9_]*$";

    fn templated(schema: Value) -> Value {
        json!({"anyOf": [schema, {"$ref": "#/definitions/template"}]})
    }

    fn kind(kind: &Kind) -> Value {
        match kind {
            Kind::Text | Kind::Path => json!({"type": "string"}),
            Kind::Int => json!({"type": ["integer", "string"]}),
            Kind::Float => json!({"type": ["number", "string"]}),
            Kind::Bool => json!({"type": ["boolean", "string"]}),
            Kind::Any => json!({}),
            Kind::Choice(values) => templated(json!({"enum": values})),
            Kind::List(item) => {
                json!({"anyOf": [{"type": "array", "items": self::kind(item)}, {"type": "string"}]})
            }
            Kind::Dict(item) => {
                templated(json!({"type": "object", "additionalProperties": self::kind(item)}))
            }
            Kind::Fields(fields) => templated(object(fields, false)),
        }
    }

    fn arg(spec: &Arg) -> Value {
        let mut out = kind(&spec.kind);
        if let (Value::Object(map), Some(description)) = (&mut out, &spec.description) {
            map.insert("description".to_owned(), json!(description));
        }
        out
    }

    fn object(args: &[(String, Arg)], required: bool) -> Value {
        let properties: Map<String, Value> = args
            .iter()
            .map(|(name, spec)| (name.clone(), arg(spec)))
            .collect();
        let needed: Vec<&str> = args
            .iter()
            .filter(|(_, spec)| required && spec.need == Need::Required)
            .map(|(name, _)| name.as_str())
            .collect();
        let mut out = json!({
            "type": "object",
            "properties": properties,
            "additionalProperties": false,
        });
        if !needed.is_empty() {
            out["required"] = json!(needed);
        }
        out
    }

    fn keyword_refs(
        groups: &[&str],
        keywords: &BTreeMap<String, Arc<Module>>,
    ) -> Map<String, Value> {
        groups
            .iter()
            .flat_map(|group| keywords[*group].args.iter())
            .map(|(name, _)| {
                (
                    name.clone(),
                    json!({"$ref": format!("#/definitions/keyword_{name}")}),
                )
            })
            .collect()
    }

    fn task_with(
        groups: &[&str],
        keywords: &BTreeMap<String, Arc<Module>>,
        extra: Map<String, Value>,
        required: &[&str],
    ) -> Value {
        let mut properties = keyword_refs(groups, keywords);
        properties.extend(extra);
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        })
    }

    fn module_args(name: &str, spec: &Module) -> Value {
        let mut forms = vec![object(&spec.args, true)];
        if FREE_FORM.contains(&name) {
            forms.push(json!({"type": "string"}));
        }
        if spec.args.iter().all(|(_, arg)| arg.need != Need::Required) {
            forms.push(json!({"type": "null"}));
        }
        if spec.args.is_empty() {
            forms = vec![json!({})];
        }
        let mut out = if forms.len() == 1 {
            forms.remove(0)
        } else {
            json!({"anyOf": forms})
        };
        if let Some(description) = &spec.description {
            out["description"] = json!(description);
        }
        out
    }

    pub fn definitions(
        modules: &BTreeMap<String, Arc<Module>>,
        keywords: &BTreeMap<String, Arc<Module>>,
    ) -> Map<String, Value> {
        let mut definitions = Map::new();
        definitions.insert(
            "template".to_owned(),
            json!({"type": "string", "pattern": "\\{\\{", "description": "a template that gives the value"}),
        );
        for group in keywords.values() {
            for (name, spec) in &group.args {
                let key = format!("keyword_{name}");
                if !definitions.contains_key(&key) {
                    definitions.insert(key, arg(spec));
                }
            }
        }
        for list in [
            "tasks",
            "pre_tasks",
            "post_tasks",
            "handlers",
            "block",
            "rescue",
            "always",
        ] {
            definitions.insert(
                format!("keyword_{list}"),
                json!({"type": "array", "items": {"$ref": "#/definitions/task"}}),
            );
        }
        let module_task = ["task", "module", "handler"];
        let mut alternatives: Vec<Value> = modules
            .iter()
            .map(|(name, spec)| {
                let extra = Map::from_iter([(name.clone(), module_args(name, spec))]);
                task_with(&module_task, keywords, extra, &[name.as_str()])
            })
            .collect();
        let mut external = task_with(&module_task, keywords, Map::new(), &[]);
        external["patternProperties"] = json!({EXTERNAL: {"description": "a module of a package"}});
        external["minProperties"] = json!(1);
        alternatives.push(external);
        alternatives.push(task_with(
            &["task", "block"],
            keywords,
            Map::new(),
            &["block"],
        ));
        for (import, target) in [
            (
                "import_tasks",
                json!({"type": "string", "description": "the task file, relative to this file"}),
            ),
            (
                "import_role",
                json!({
                    "type": "object",
                    "properties": {"name": {"type": "string", "description": "the role"}},
                    "required": ["name"],
                    "additionalProperties": false,
                }),
            ),
        ] {
            let extra = Map::from_iter([(import.to_owned(), target)]);
            alternatives.push(task_with(&["import"], keywords, extra, &[import]));
        }
        definitions.insert("task".to_owned(), json!({"anyOf": alternatives}));
        let mut role = object(&keywords["role"].args, true);
        role["properties"]["role"] = json!({"type": "string", "description": "the role's name"});
        definitions.insert(
            "keyword_roles".to_owned(),
            json!({"type": "array", "items": {"anyOf": [{"type": "string"}, role]}}),
        );
        let play = task_with(&["play"], keywords, Map::new(), &["hosts"]);
        let import = json!({
            "type": "object",
            "properties": {
                "import_playbook": {"type": "string", "description": "a playbook to run here, relative to this one"},
                "name": {"type": "string"},
            },
            "required": ["import_playbook"],
            "additionalProperties": false,
        });
        definitions.insert("play".to_owned(), json!({"anyOf": [play, import]}));
        definitions
    }

    pub fn document(title: &str, items: &str, definitions: &Map<String, Value>) -> String {
        let schema = json!({
            "$schema": "http://json-schema.org/draft-07/schema#",
            "title": title,
            "type": "array",
            "items": {"$ref": format!("#/definitions/{items}")},
            "definitions": definitions,
        });
        let mut out = serde_json::to_string_pretty(&schema).unwrap();
        out.push('\n');
        out
    }
}
