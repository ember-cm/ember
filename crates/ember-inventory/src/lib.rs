//! Hosts, groups and the variable layers of each host.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use ember_model::Error;
use ember_model::{Node, Origin, Value};
use indexmap::IndexMap;

pub const ALL: &str = "all";

#[derive(Debug, Default)]
pub struct Group {
    pub parents: Vec<String>,
    pub children: Vec<String>,
    pub hosts: Vec<String>,
    pub vars: Vec<Node>,
}

#[derive(Debug, Default)]
pub struct Host {
    pub groups: Vec<String>,
    pub vars: Vec<Node>,
}

#[derive(Debug)]
pub struct Inventory {
    root: PathBuf,
    shown: PathBuf,
    shared: Option<PathBuf>,
    file: Arc<str>,
    groups: IndexMap<String, Group>,
    hosts: IndexMap<String, Host>,
    depth: HashMap<String, usize>,
}

impl Inventory {
    pub fn load(path: &Path) -> Result<Self, Error> {
        Self::load_in(path, None)
    }

    pub fn load_in(path: &Path, project: Option<&Path>) -> Result<Self, Error> {
        let root = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let shown = project.map_or_else(|| root.clone(), Path::to_path_buf);
        let shared = project
            .filter(|project| *project != root)
            .map(Path::to_path_buf);
        let file: Arc<str> = Arc::from(display_name(&shown, path).as_str());
        let source = fs::read_to_string(path).map_err(|error| {
            Error::new(start(&file), format!("cannot read the inventory: {error}"))
        })?;
        let node = ember_yaml::load(&source, &file)?;
        let mut inventory = Self {
            root,
            shown,
            shared,
            file,
            groups: IndexMap::new(),
            hosts: IndexMap::new(),
            depth: HashMap::new(),
        };
        inventory.groups.insert(ALL.to_owned(), Group::default());
        match node.value {
            Value::Map(groups) => {
                for (name, group) in groups {
                    inventory.add_group(name, group, None)?;
                }
            }
            Value::Null => {}
            _ => {
                return Err(Error::new(
                    node.origin,
                    "an inventory must be a map of groups",
                ));
            }
        }
        let orphans: Vec<String> = inventory
            .groups
            .iter()
            .filter(|(name, group)| name.as_str() != ALL && group.parents.is_empty())
            .map(|(name, _)| name.clone())
            .collect();
        for name in orphans {
            inventory.link(ALL, &name);
        }
        inventory.compute_depths()?;
        Ok(inventory)
    }

    pub fn hosts(&self) -> impl Iterator<Item = &str> {
        self.hosts.keys().map(String::as_str)
    }

    pub fn host(&self, name: &str) -> Option<&Host> {
        self.hosts.get(name)
    }

    pub fn groups(&self) -> impl Iterator<Item = &str> {
        self.groups.keys().map(String::as_str)
    }

    pub fn group(&self, name: &str) -> Option<&Group> {
        self.groups.get(name)
    }

    pub fn matching(&self, patterns: &[String]) -> Vec<&str> {
        let mut wanted: HashSet<&str> = HashSet::new();
        let mut positive = false;
        for pattern in patterns {
            if !pattern.starts_with(['!', '&']) {
                positive = true;
                wanted.extend(self.expand(pattern));
            }
        }
        if !positive {
            wanted.extend(self.hosts.keys().map(String::as_str));
        }
        for pattern in patterns {
            if let Some(name) = pattern.strip_prefix('&') {
                let within = self.expand(name);
                wanted.retain(|host| within.contains(host));
            }
        }
        for pattern in patterns {
            if let Some(name) = pattern.strip_prefix('!') {
                let without = self.expand(name);
                wanted.retain(|host| !without.contains(host));
            }
        }
        self.hosts
            .keys()
            .map(String::as_str)
            .filter(|host| wanted.contains(host))
            .collect()
    }

    pub fn unknown<'p>(&self, patterns: &'p [String]) -> Vec<(&'p str, Option<&str>)> {
        let known: Vec<&str> = std::iter::once(ALL)
            .chain(self.groups.keys().map(String::as_str))
            .chain(self.hosts.keys().map(String::as_str))
            .collect();
        patterns
            .iter()
            .map(|pattern| pattern.trim_start_matches(['!', '&']))
            .filter(|name| !known.iter().any(|known| glob(name, known)))
            .map(|name| (name, ember_model::closest(name, &known)))
            .collect()
    }

    fn expand(&self, name: &str) -> HashSet<&str> {
        let mut found = HashSet::new();
        if name.contains('*') {
            for group in self.groups.keys().filter(|group| glob(name, group)) {
                found.extend(self.expand(group));
            }
            found.extend(
                self.hosts
                    .keys()
                    .map(String::as_str)
                    .filter(|host| glob(name, host)),
            );
        } else if name == ALL {
            found.extend(self.hosts.keys().map(String::as_str));
        } else if self.groups.contains_key(name) {
            let mut pending = vec![name];
            let mut seen: HashSet<&str> = HashSet::new();
            while let Some(group) = pending.pop() {
                if !seen.insert(group) {
                    continue;
                }
                if let Some(group) = self.groups.get(group) {
                    found.extend(group.hosts.iter().map(String::as_str));
                    pending.extend(group.children.iter().map(String::as_str));
                }
            }
        } else if let Some((host, _)) = self.hosts.get_key_value(name) {
            found.insert(host.as_str());
        }
        found
    }

    pub fn groups_of(&self, host: &str) -> Vec<&str> {
        let Some(entry) = self.hosts.get(host) else {
            return Vec::new();
        };
        let mut found: HashSet<&str> = HashSet::new();
        let mut pending: Vec<&str> = entry.groups.iter().map(String::as_str).collect();
        pending.push(ALL);
        while let Some(name) = pending.pop() {
            if found.insert(name)
                && let Some(group) = self.groups.get(name)
            {
                pending.extend(group.parents.iter().map(String::as_str));
            }
        }
        let mut groups: Vec<&str> = found.into_iter().collect();
        groups.sort_by(|a, b| {
            let depth_a = self.depth.get(*a).copied().unwrap_or_default();
            let depth_b = self.depth.get(*b).copied().unwrap_or_default();
            depth_a.cmp(&depth_b).then_with(|| a.cmp(b))
        });
        groups
    }

    pub fn layers(&self, host: &str) -> Result<Vec<Node>, Error> {
        let Some(entry) = self.hosts.get(host) else {
            return Err(Error::new(
                start(&self.file),
                format!("host `{host}` is not in the inventory"),
            ));
        };
        let mut layers = Vec::new();
        if let Some(shared) = &self.shared {
            for name in self.groups_of(host) {
                layers.extend(self.vars_files(shared, "group_vars", name)?);
            }
            layers.extend(self.vars_files(shared, "host_vars", host)?);
        }
        for name in self.groups_of(host) {
            if let Some(group) = self.groups.get(name) {
                layers.extend(group.vars.iter().cloned());
            }
            layers.extend(self.vars_files(&self.root, "group_vars", name)?);
        }
        layers.extend(entry.vars.iter().cloned());
        layers.extend(self.vars_files(&self.root, "host_vars", host)?);
        Ok(layers)
    }

    fn add_group(&mut self, name: String, node: Node, parent: Option<&str>) -> Result<(), Error> {
        check_name(&name, "group", &node.origin)?;
        self.groups.entry(name.clone()).or_default();
        if let Some(parent) = parent {
            self.link(parent, &name);
        }
        let entries = match node.value {
            Value::Map(entries) => entries,
            Value::Null => return Ok(()),
            _ => {
                return Err(
                    Error::new(node.origin, format!("group `{name}` must be a map"))
                        .hint("a group has hosts, vars and children"),
                );
            }
        };
        for (key, value) in entries {
            match key.as_str() {
                "hosts" => self.hosts_of(&name, value)?,
                "vars" => match value.value {
                    Value::Map(_) => {
                        if let Some(group) = self.groups.get_mut(&name) {
                            group.vars.push(value);
                        }
                    }
                    Value::Null => {}
                    _ => return Err(Error::new(value.origin, "vars must be a map")),
                },
                "children" => match value.value {
                    Value::Map(children) => {
                        for (child, node) in children {
                            self.add_group(child, node, Some(&name))?;
                        }
                    }
                    Value::Null => {}
                    _ => return Err(Error::new(value.origin, "children must be a map of groups")),
                },
                _ => {
                    return Err(Error::new(
                        value.origin,
                        format!("unknown key `{key}` in group `{name}`"),
                    )
                    .hint("a group has hosts, vars and children"));
                }
            }
        }
        Ok(())
    }

    fn hosts_of(&mut self, group: &str, node: Node) -> Result<(), Error> {
        let entries = match node.value {
            Value::Map(entries) => entries,
            Value::Null => return Ok(()),
            _ => {
                return Err(Error::new(node.origin, "hosts must be a map of host names")
                    .hint("write each host as a key, such as `web1.example.com:`"));
            }
        };
        for (name, vars) in entries {
            check_name(&name, "host", &vars.origin)?;
            let host = self.hosts.entry(name.clone()).or_default();
            if !host.groups.iter().any(|g| g == group) {
                host.groups.push(group.to_owned());
            }
            match vars.value {
                Value::Map(_) => host.vars.push(vars),
                Value::Null => {}
                _ => {
                    return Err(Error::new(
                        vars.origin,
                        format!("the variables of host `{name}` must be a map"),
                    ));
                }
            }
            if let Some(entry) = self.groups.get_mut(group)
                && !entry.hosts.contains(&name)
            {
                entry.hosts.push(name);
            }
        }
        Ok(())
    }

    fn link(&mut self, parent: &str, child: &str) {
        if let Some(group) = self.groups.get_mut(child)
            && !group.parents.iter().any(|p| p == parent)
        {
            group.parents.push(parent.to_owned());
        }
        if let Some(group) = self.groups.get_mut(parent)
            && !group.children.iter().any(|c| c == child)
        {
            group.children.push(child.to_owned());
        }
    }

    fn compute_depths(&mut self) -> Result<(), Error> {
        let names: Vec<String> = self.groups.keys().cloned().collect();
        let mut depth = HashMap::new();
        for name in &names {
            let mut visiting = Vec::new();
            self.depth_of(name, &mut depth, &mut visiting)?;
        }
        self.depth = depth;
        Ok(())
    }

    fn depth_of(
        &self,
        name: &str,
        known: &mut HashMap<String, usize>,
        visiting: &mut Vec<String>,
    ) -> Result<usize, Error> {
        if let Some(depth) = known.get(name) {
            return Ok(*depth);
        }
        if visiting.iter().any(|v| v == name) {
            visiting.push(name.to_owned());
            return Err(Error::new(
                start(&self.file),
                format!("groups contain each other: {}", visiting.join(" -> ")),
            ));
        }
        visiting.push(name.to_owned());
        let mut depth = 0usize;
        if let Some(group) = self.groups.get(name) {
            for parent in &group.parents {
                depth = depth.max(self.depth_of(parent, known, visiting)?.saturating_add(1));
            }
        }
        visiting.pop();
        known.insert(name.to_owned(), depth);
        Ok(depth)
    }

    fn vars_files(&self, dir: &Path, kind: &str, name: &str) -> Result<Vec<Node>, Error> {
        let base = dir.join(kind);
        let mut sources: Vec<PathBuf> = ["yml", "yaml"]
            .iter()
            .map(|ext| base.join(format!("{name}.{ext}")))
            .filter(|path| path.is_file())
            .collect();
        let dir = base.join(name);
        if dir.is_dir() {
            sources.push(dir);
        }
        if let [first, second, ..] = sources.as_slice() {
            return Err(Error::new(
                start(&display_name(&self.shown, second)),
                format!("variables for `{name}` are defined twice"),
            )
            .hint(format!(
                "merge them with {} into one place",
                display_name(&self.shown, first)
            )));
        }
        let mut files = Vec::new();
        for source in sources {
            if source.is_dir() {
                collect_dir(&self.shown, &source, &mut files)?;
            } else {
                files.push(source);
            }
        }
        let mut layers = Vec::with_capacity(files.len());
        for file in files {
            let name = display_name(&self.shown, &file);
            let text = fs::read_to_string(&file).map_err(|error| {
                Error::new(start(&name), format!("cannot read the file: {error}"))
            })?;
            layers.push(ember_yaml::load(&text, &name)?);
        }
        Ok(layers)
    }
}

fn collect_dir(root: &Path, dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), Error> {
    let shown = display_name(root, dir);
    let entries = fs::read_dir(dir).map_err(|error| {
        Error::new(start(&shown), format!("cannot read the directory: {error}"))
    })?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            Error::new(start(&shown), format!("cannot read the directory: {error}"))
        })?;
        paths.push(entry.path());
    }
    paths.sort();
    for path in paths {
        let hidden = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_none_or(|name| name.starts_with('.') || name.ends_with('~'));
        if hidden {
            continue;
        }
        if path.is_dir() {
            collect_dir(root, &path, files)?;
        } else if matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("yml" | "yaml")
        ) {
            files.push(path);
        } else {
            return Err(Error::new(
                start(&display_name(root, &path)),
                "variable files must end in .yml or .yaml",
            ));
        }
    }
    Ok(())
}

fn check_name(name: &str, kind: &str, origin: &Origin) -> Result<(), Error> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
        return Err(Error::new(
            origin.clone(),
            format!("invalid {kind} name `{name}`"),
        ));
    }
    if kind == "host" && name.contains('[') {
        return Err(
            Error::new(origin.clone(), format!("invalid host name `{name}`"))
                .hint("host ranges such as web[01:10] are not supported"),
        );
    }
    Ok(())
}

fn display_name(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

fn start(file: &str) -> Origin {
    Origin {
        file: Arc::from(file),
        line: 1,
        column: 1,
    }
}

fn glob(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(first) = parts.next() else {
        return pattern == text;
    };
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    for part in middle {
        match rest.find(part) {
            Some(at) => rest = rest.get(at + part.len()..).unwrap_or_default(),
            None => return false,
        }
    }
    rest.len() >= last.len() && rest.ends_with(last)
}
