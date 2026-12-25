//! Playbooks, plays, roles and tasks.

pub mod keys;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use ember_model::Error;
use ember_model::{Map, Node, Origin, Value};

pub const MAX_IMPORT_DEPTH: usize = 64;

#[derive(Clone, Debug)]
pub struct Playbook {
    pub plays: Vec<Play>,
}

#[derive(Clone, Debug)]
pub struct Play {
    pub name: Option<String>,
    pub hosts: Vec<String>,
    pub needs: Option<Vec<(String, Origin)>>,
    pub vars: Vec<Node>,
    pub roles: Vec<Role>,
    pub pre_tasks: Vec<Task>,
    pub tasks: Vec<Task>,
    pub post_tasks: Vec<Task>,
    pub handlers: Vec<Task>,
    pub keywords: Map,
    pub origin: Origin,
}

#[derive(Clone, Debug)]
pub struct Role {
    pub name: String,
    pub imported: bool,
    pub params: Option<Node>,
    pub defaults: Option<Node>,
    pub vars: Option<Node>,
    pub tasks: Vec<Task>,
    pub handlers: Vec<Task>,
    pub keywords: Map,
    pub origin: Origin,
}

#[derive(Clone, Debug, Default)]
pub struct Scope {
    pub defaults: Option<Node>,
    pub vars: Vec<Node>,
}

impl Role {
    pub fn scope(&self) -> Scope {
        Scope {
            defaults: self.defaults.clone(),
            vars: self.vars.iter().chain(&self.params).cloned().collect(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Task {
    Module(ModuleTask),
    Block(Block),
}

#[derive(Clone, Debug)]
pub struct ModuleTask {
    pub name: Option<String>,
    pub module: String,
    pub args: Node,
    pub keywords: Map,
    pub origin: Origin,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub name: Option<String>,
    pub block: Vec<Task>,
    pub rescue: Vec<Task>,
    pub always: Vec<Task>,
    pub keywords: Map,
    pub scope: Option<Scope>,
    pub origin: Origin,
}

pub fn load(path: &Path) -> Result<Playbook, Error> {
    let root = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut loader = Loader {
        root,
        stack: Vec::new(),
        imported: Vec::new(),
    };
    let plays = loader.playbook(path, None)?;
    Ok(Playbook { plays })
}

struct Loader {
    root: PathBuf,
    stack: Vec<PathBuf>,
    imported: Vec<Role>,
}

impl Loader {
    fn display(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
    }

    fn read(&self, path: &Path, from: Option<&Origin>) -> Result<Node, Error> {
        let shown = self.display(path);
        let origin = from.cloned().unwrap_or_else(|| start(&shown));
        let text = fs::read_to_string(path)
            .map_err(|error| Error::new(origin, format!("cannot read `{shown}`: {error}")))?;
        ember_yaml::load(&text, &shown)
    }

    fn vars_file(&self, args: Node, dir: &Path) -> Result<Node, Error> {
        let origin = args.origin.clone();
        let (file, under) = match args.value {
            Value::Map(mut spec) => {
                check_keys(&spec, &[&["file", "name"]], "include_vars")?;
                let under = match spec.shift_remove("name") {
                    Some(name) => Some(text(&name, "name")?),
                    None => None,
                };
                match spec.shift_remove("file") {
                    Some(file) => (text(&file, "file")?, under),
                    None => return Err(Error::new(origin, "include_vars needs a file")),
                }
            }
            _ => (text(&args, "include_vars")?, None),
        };
        if file.contains("{{") || file.contains("{%") {
            return Err(
                Error::new(origin, "the file of `include_vars` cannot use templates")
                    .hint("use one `include_vars` per file, each with its own `when`"),
            );
        }
        let beside = dir.join(&file);
        let in_role = parent(dir).join("vars").join(&file);
        let path = if dir.ends_with("tasks") && in_role.is_file() {
            in_role
        } else {
            beside
        };
        let node = self.read(&path, Some(&origin))?;
        let Value::Map(_) = node.value else {
            return Err(Error::new(
                node.origin,
                "a vars file must be a map of variable names and values",
            ));
        };
        Ok(match under {
            Some(key) => Node {
                value: Value::Map([(key, node)].into_iter().collect()),
                tag: None,
                origin,
            },
            None => node,
        })
    }

    fn enter(&mut self, path: &Path, from: Option<&Origin>) -> Result<(), Error> {
        let shown = self.display(path);
        let origin = from.cloned().unwrap_or_else(|| start(&shown));
        let key = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if self.stack.contains(&key) {
            return Err(Error::new(origin, format!("`{shown}` imports itself")));
        }
        if self.stack.len() >= MAX_IMPORT_DEPTH {
            return Err(Error::new(
                origin,
                format!("imports are nested deeper than {MAX_IMPORT_DEPTH} levels"),
            ));
        }
        self.stack.push(key);
        Ok(())
    }

    fn leave(&mut self) {
        self.stack.pop();
    }

    fn playbook(&mut self, path: &Path, from: Option<&Origin>) -> Result<Vec<Play>, Error> {
        self.enter(path, from)?;
        let node = self.read(path, from)?;
        let dir = parent(path);
        let mut plays = Vec::new();
        for entry in list(Some(node), "a playbook")? {
            let Value::Map(map) = &entry.value else {
                return Err(Error::new(
                    entry.origin,
                    "each entry of a playbook must be a play or an import_playbook",
                ));
            };
            if let Some(target) = map.get("import_playbook") {
                check_keys(map, &[&["import_playbook", "name"]], "an import_playbook")?;
                let file = text(target, "import_playbook")?;
                plays.extend(self.playbook(&dir.join(file), Some(&target.origin))?);
            } else {
                plays.push(self.play(entry, &dir)?);
            }
        }
        self.leave();
        Ok(plays)
    }

    fn play(&mut self, node: Node, dir: &Path) -> Result<Play, Error> {
        let origin = node.origin;
        let Value::Map(mut map) = node.value else {
            return Err(Error::new(origin, "a play must be a map"));
        };
        check_keys(&map, &[keys::PLAY], "a play")?;
        let name = optional_text(map.shift_remove("name"), "name")?;
        let Some(hosts) = map.shift_remove("hosts") else {
            return Err(Error::new(origin, "a play needs `hosts`"));
        };
        let hosts = patterns(hosts)?;
        let needs = match map.shift_remove("needs") {
            Some(node) => Some(
                list(Some(node), "needs")?
                    .iter()
                    .map(|node| Ok((text(node, "needs")?, node.origin.clone())))
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            None => None,
        };
        let mut vars = Vec::new();
        if let Some(node) = map.shift_remove("vars") {
            vars.extend(vars_map(node)?);
        }
        for file in list(map.shift_remove("vars_files"), "vars_files")? {
            let path = dir.join(text(&file, "vars_files")?);
            vars.extend(vars_map(self.read(&path, Some(&file.origin))?)?);
        }
        let mut roles = Vec::new();
        for entry in list(map.shift_remove("roles"), "roles")? {
            roles.push(self.role_entry(entry)?);
        }
        let pre_tasks = self.tasks(map.shift_remove("pre_tasks"), dir, false)?;
        let tasks = self.tasks(map.shift_remove("tasks"), dir, false)?;
        let post_tasks = self.tasks(map.shift_remove("post_tasks"), dir, false)?;
        let handlers = self.tasks(map.shift_remove("handlers"), dir, true)?;
        roles.append(&mut self.imported);
        Ok(Play {
            name,
            hosts,
            needs,
            vars,
            roles,
            pre_tasks,
            tasks,
            post_tasks,
            handlers,
            keywords: map,
            origin,
        })
    }

    fn role_entry(&mut self, node: Node) -> Result<Role, Error> {
        let origin = node.origin.clone();
        match node.value {
            Value::Str(name) => self.role(&name, None, Map::new(), origin, false),
            Value::Map(mut map) => {
                check_keys(&map, &[keys::ROLE_ENTRY], "a role entry")?;
                let Some(name) = map.shift_remove("role") else {
                    return Err(Error::new(origin, "a role entry needs `role`"));
                };
                let name = text(&name, "role")?;
                let params = map
                    .shift_remove("vars")
                    .map(vars_map)
                    .transpose()?
                    .flatten();
                self.role(&name, params, map, origin, false)
            }
            _ => Err(Error::new(
                origin,
                "a role entry must be a role name or a map",
            )),
        }
    }

    fn role(
        &mut self,
        name: &str,
        params: Option<Node>,
        keywords: Map,
        origin: Origin,
        imported: bool,
    ) -> Result<Role, Error> {
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
            return Err(Error::new(origin, format!("invalid role name `{name}`")));
        }
        let dir = self.root.join("roles").join(name);
        if !dir.is_dir() {
            return Err(Error::new(origin, format!("role `{name}` not found"))
                .hint(format!("looked in {}", self.display(&dir))));
        }
        self.enter(&dir, Some(&origin))?;
        let defaults = self
            .main(&dir.join("defaults"))?
            .map(vars_map)
            .transpose()?
            .flatten();
        let vars = self
            .main(&dir.join("vars"))?
            .map(vars_map)
            .transpose()?
            .flatten();
        let tasks_dir = dir.join("tasks");
        let tasks = self.main(&tasks_dir)?;
        let tasks = self.tasks(tasks, &tasks_dir, false)?;
        let handlers_dir = dir.join("handlers");
        let handlers = self.main(&handlers_dir)?;
        let handlers = self.tasks(handlers, &handlers_dir, true)?;
        self.leave();
        Ok(Role {
            name: name.to_owned(),
            imported,
            params,
            defaults,
            vars,
            tasks,
            handlers,
            keywords,
            origin,
        })
    }

    fn main(&self, dir: &Path) -> Result<Option<Node>, Error> {
        let found: Vec<PathBuf> = ["main.yml", "main.yaml"]
            .iter()
            .map(|file| dir.join(file))
            .filter(|path| path.is_file())
            .collect();
        match found.as_slice() {
            [] => Ok(None),
            [path] => self.read(path, None).map(Some),
            [first, second, ..] => Err(Error::new(start(&self.display(second)), "defined twice")
                .hint(format!("merge it into {}", self.display(first)))),
        }
    }

    fn tasks(&mut self, node: Option<Node>, dir: &Path, handler: bool) -> Result<Vec<Task>, Error> {
        let mut tasks = Vec::new();
        for item in list(node, "a task list")? {
            tasks.push(self.task(item, dir, handler)?);
        }
        Ok(tasks)
    }

    fn task(&mut self, node: Node, dir: &Path, handler: bool) -> Result<Task, Error> {
        let origin = node.origin;
        let Value::Map(mut map) = node.value else {
            return Err(Error::new(origin, "a task must be a map"));
        };
        for (key, value) in &map {
            if let Some(hint) = keys::hint(key) {
                return Err(
                    Error::new(value.origin.clone(), format!("`{key}` is not supported"))
                        .hint(hint),
                );
            }
        }
        if map.contains_key("block") {
            check_keys(&map, &[keys::COMMON, keys::BLOCK], "a block")?;
            let name = optional_text(map.shift_remove("name"), "name")?;
            let block = self.tasks(map.shift_remove("block"), dir, handler)?;
            let rescue = self.tasks(map.shift_remove("rescue"), dir, handler)?;
            let always = self.tasks(map.shift_remove("always"), dir, handler)?;
            return Ok(Task::Block(Block {
                name,
                block,
                rescue,
                always,
                keywords: map,
                scope: None,
                origin,
            }));
        }
        if let Some(target) = map.shift_remove("import_tasks") {
            check_keys(&map, &[keys::IMPORT], "an import_tasks")?;
            let name = optional_text(map.shift_remove("name"), "name")?;
            let file = dir.join(import_file(target.clone())?);
            self.enter(&file, Some(&target.origin))?;
            let node = self.read(&file, Some(&target.origin))?;
            let block = self.tasks(Some(node), &parent(&file), handler)?;
            self.leave();
            return Ok(Task::Block(Block {
                name,
                block,
                rescue: Vec::new(),
                always: Vec::new(),
                keywords: map,
                scope: None,
                origin,
            }));
        }
        if let Some(target) = map.shift_remove("import_role") {
            check_keys(&map, &[keys::IMPORT], "an import_role")?;
            let name = optional_text(map.shift_remove("name"), "name")?;
            let Value::Map(mut spec) = target.value else {
                return Err(Error::new(
                    target.origin,
                    "import_role needs a map with `name`",
                ));
            };
            check_keys(&spec, &[&["name"]], "import_role")?;
            let Some(role) = spec.shift_remove("name") else {
                return Err(Error::new(
                    target.origin,
                    "import_role needs a map with `name`",
                ));
            };
            let role = self.role(
                &text(&role, "name")?,
                None,
                Map::new(),
                origin.clone(),
                true,
            )?;
            let block = role.tasks.clone();
            let scope = Some(role.scope());
            self.imported.push(role);
            return Ok(Task::Block(Block {
                name,
                block,
                rescue: Vec::new(),
                always: Vec::new(),
                keywords: map,
                scope,
                origin,
            }));
        }
        let allowed: &[&[&str]] = if handler {
            &[keys::COMMON, keys::MODULE_TASK, keys::HANDLER]
        } else {
            &[keys::COMMON, keys::MODULE_TASK]
        };
        let modules: Vec<String> = map
            .keys()
            .filter(|key| !allowed.iter().any(|set| set.contains(&key.as_str())))
            .cloned()
            .collect();
        let module = match modules.as_slice() {
            [module] => module.clone(),
            [] => return Err(Error::new(origin, "this task has no module")),
            _ => {
                return Err(Error::new(
                    origin,
                    format!("this task has more than one module: {}", modules.join(", ")),
                )
                .hint("if one of them is meant as a keyword, check its spelling"));
            }
        };
        let Some(args) = map.shift_remove(&module) else {
            return Err(Error::new(origin, "this task has no module"));
        };
        check_module_name(&module, &args.origin)?;
        let args = if module == "include_vars" {
            self.vars_file(args, dir)?
        } else {
            args
        };
        let name = optional_text(map.shift_remove("name"), "name")?;
        Ok(Task::Module(ModuleTask {
            name,
            module,
            args,
            keywords: map,
            origin,
        }))
    }
}

fn import_file(node: Node) -> Result<String, Error> {
    match node.value {
        Value::Map(mut spec) => {
            check_keys(&spec, &[&["file"]], "import_tasks")?;
            match spec.shift_remove("file") {
                Some(file) => text(&file, "file"),
                None => Err(Error::new(node.origin, "import_tasks needs a file")),
            }
        }
        _ => text(&node, "import_tasks"),
    }
}

fn check_keys(map: &Map, allowed: &[&[&str]], what: &str) -> Result<(), Error> {
    for (key, value) in map {
        if let Some(hint) = keys::hint(key) {
            return Err(
                Error::new(value.origin.clone(), format!("`{key}` is not supported")).hint(hint),
            );
        }
        if !allowed.iter().any(|set| set.contains(&key.as_str())) {
            return Err(Error::new(
                value.origin.clone(),
                format!("unknown key `{key}` in {what}"),
            ));
        }
    }
    Ok(())
}

fn check_module_name(name: &str, origin: &Origin) -> Result<(), Error> {
    let parts: Vec<&str> = name.split('.').collect();
    let valid = (1..=2).contains(&parts.len()) && parts.iter().all(|part| is_identifier(part));
    if valid {
        return Ok(());
    }
    let error = Error::new(origin.clone(), format!("invalid module name `{name}`"));
    Err(match name.strip_prefix("ansible.") {
        Some(rest) => error.hint(format!(
            "built-in modules have bare names: write `{}`",
            rest.rsplit('.').next().unwrap_or(rest)
        )),
        None => error.hint("module names are `name` or `namespace.name`"),
    })
}

fn is_identifier(part: &str) -> bool {
    let mut chars = part.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn patterns(node: Node) -> Result<Vec<String>, Error> {
    let items = match node.value {
        Value::Str(text) => vec![text],
        Value::List(items) => items
            .iter()
            .map(|item| text(item, "hosts"))
            .collect::<Result<_, _>>()?,
        _ => {
            return Err(Error::new(
                node.origin,
                "hosts must be a pattern or a list of patterns",
            ));
        }
    };
    let patterns: Vec<String> = items
        .iter()
        .flat_map(|item| item.split([':', ',']))
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect();
    if patterns.is_empty() {
        return Err(Error::new(node.origin, "hosts is empty"));
    }
    Ok(patterns)
}

fn vars_map(node: Node) -> Result<Option<Node>, Error> {
    match node.value {
        Value::Map(_) => Ok(Some(node)),
        Value::Null => Ok(None),
        _ => Err(Error::new(
            node.origin,
            "variables must be a map of names to values",
        )),
    }
}

fn list(node: Option<Node>, what: &str) -> Result<Vec<Node>, Error> {
    match node {
        None => Ok(Vec::new()),
        Some(node) => match node.value {
            Value::List(items) => Ok(items),
            Value::Null => Ok(Vec::new()),
            _ => Err(Error::new(node.origin, format!("{what} must be a list"))),
        },
    }
}

fn text(node: &Node, what: &str) -> Result<String, Error> {
    match &node.value {
        Value::Str(text) => Ok(text.clone()),
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{what}` must be text"),
        )),
    }
}

fn optional_text(node: Option<Node>, what: &str) -> Result<Option<String>, Error> {
    node.map(|node| text(&node, what)).transpose()
}

fn parent(path: &Path) -> PathBuf {
    path.parent().map(Path::to_path_buf).unwrap_or_default()
}

fn start(file: &str) -> Origin {
    Origin {
        file: Arc::from(file),
        line: 1,
        column: 1,
    }
}
