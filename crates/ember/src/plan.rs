use std::collections::BTreeMap;
use std::path::Path;

use ember_inventory::Inventory;
use ember_model::{Error, Map, Node, Origin, Value};
use ember_playbook::{Block, ModuleTask, Play, Task};
use ember_template::Templar;

use crate::connection::Destination;
use crate::{builtins, destination, scope};

const TASK_KEYWORDS: &[&str] = &["secret"];

#[derive(Debug)]
pub struct Plan {
    pub plays: Vec<PlayPlan>,
}

#[derive(Debug)]
pub struct PlayPlan {
    pub name: String,
    pub hosts: Vec<HostPlan>,
}

#[derive(Debug)]
pub struct HostPlan {
    pub host: String,
    pub destination: Destination,
    pub steps: Vec<Step>,
}

#[derive(Debug)]
pub struct Step {
    pub title: String,
    pub name: String,
    pub origin: Origin,
    pub module: String,
    pub args: Vec<u8>,
    pub secret: bool,
}

impl Plan {
    pub fn tasks(&self) -> usize {
        self.plays
            .iter()
            .map(|play| play.hosts.first().map_or(0, |host| host.steps.len()))
            .sum()
    }
}

#[derive(Debug, Default)]
pub struct Problems {
    found: BTreeMap<String, Vec<String>>,
}

impl Problems {
    fn add(&mut self, message: String, host: Option<&str>) {
        let hosts = self.found.entry(message).or_default();
        if let Some(host) = host {
            if !hosts.iter().any(|known| known == host) {
                hosts.push(host.to_owned());
            }
        }
    }

    fn error(&mut self, error: &Error, host: Option<&str>) {
        self.add(error.to_string(), host);
    }

    pub fn is_empty(&self) -> bool {
        self.found.is_empty()
    }

    pub fn messages(&self) -> Vec<String> {
        let mut found: Vec<_> = self.found.iter().collect();
        found.sort_by_cached_key(|(message, _)| position(message));
        found
            .into_iter()
            .map(|(message, hosts)| match hosts.as_slice() {
                [] => message.clone(),
                hosts => format!("{message}\n  on: {}", hosts.join(", ")),
            })
            .collect()
    }
}

fn position(message: &str) -> (String, u64, u64) {
    let mut parts = message.splitn(4, ':');
    let file = parts.next().unwrap_or_default().to_owned();
    let mut number = || parts.next().and_then(|part| part.parse().ok()).unwrap_or(0);
    let line = number();
    let column = number();
    (file, line, column)
}

struct Shape<'a> {
    name: Option<&'a str>,
    task: &'a ModuleTask,
}

pub fn build(inventory: &Inventory, path: &Path) -> Result<Plan, Problems> {
    let mut problems = Problems::default();
    let playbook = match ember_playbook::load(path) {
        Ok(playbook) => playbook,
        Err(error) => {
            problems.error(&error, None);
            return Err(problems);
        }
    };
    let mut plays = Vec::new();
    for play in &playbook.plays {
        if let Some(plan) = play_plan(inventory, path, play, &mut problems) {
            plays.push(plan);
        }
    }
    let mut seen: Vec<(&str, &str, &Destination)> = Vec::new();
    for play in &plays {
        for host in &play.hosts {
            match seen.iter().find(|(name, _, _)| *name == host.host) {
                Some((_, first, destination)) if *destination != &host.destination => {
                    problems.add(
                        format!(
                            "host `{}` connects differently in play `{first}` and play `{}`\n  hint: set `connection` in the inventory, not in play variables",
                            host.host, play.name
                        ),
                        None,
                    );
                }
                Some(_) => {}
                None => seen.push((&host.host, &play.name, &host.destination)),
            }
        }
    }
    if problems.is_empty() {
        Ok(Plan { plays })
    } else {
        Err(problems)
    }
}

fn play_plan(
    inventory: &Inventory,
    path: &Path,
    play: &Play,
    problems: &mut Problems,
) -> Option<PlayPlan> {
    let name = play.name.clone().unwrap_or_else(|| play.hosts.join(", "));
    for (key, value) in &play.keywords {
        problems.error(&not_yet(key, value), None);
    }
    if let Some(first) = play.needs.first() {
        problems.add(
            format!("{}: `needs` is not supported yet (`{first}`)", play.origin),
            None,
        );
    }
    let hosts = inventory.matching(&play.hosts);
    if hosts.is_empty() {
        problems.add(
            format!("{}: play `{name}` matches no hosts", play.origin),
            None,
        );
    }
    let mut shapes = Vec::new();
    let roles = play.roles.iter().filter(|role| !role.imported);
    let lists = std::iter::once(&play.pre_tasks)
        .chain(roles.map(|role| &role.tasks))
        .chain([&play.tasks, &play.post_tasks]);
    for list in lists {
        collect(list, &mut shapes, problems);
    }
    let mut host_plans = Vec::new();
    for host in hosts {
        if let Some(plan) = host_plan(inventory, path, play, host, &shapes, problems) {
            host_plans.push(plan);
        }
    }
    Some(PlayPlan {
        name,
        hosts: host_plans,
    })
}

fn collect<'a>(tasks: &'a [Task], shapes: &mut Vec<Shape<'a>>, problems: &mut Problems) {
    for task in tasks {
        match task {
            Task::Module(task) => {
                for (key, value) in &task.keywords {
                    if !TASK_KEYWORDS.contains(&key.as_str()) {
                        problems.error(&not_yet(key, value), None);
                    }
                }
                if !ember_modules::AVAILABLE.contains(&task.module.as_str()) {
                    problems.error(&unavailable(task), None);
                }
                shapes.push(Shape {
                    name: task.name.as_deref(),
                    task,
                });
            }
            Task::Block(block) => {
                block_checks(block, problems);
                collect(&block.block, shapes, problems);
            }
        }
    }
}

fn block_checks(block: &Block, problems: &mut Problems) {
    for (key, value) in &block.keywords {
        problems.error(&not_yet(key, value), None);
    }
    for (key, list) in [("rescue", &block.rescue), ("always", &block.always)] {
        if !list.is_empty() {
            problems.add(
                format!("{}: `{key}` is not supported yet", block.origin),
                None,
            );
        }
    }
}

fn not_yet(key: &str, value: &Node) -> Error {
    Error::new(
        value.origin.clone(),
        format!("`{key}` is not supported yet"),
    )
}

fn unavailable(task: &ModuleTask) -> Error {
    let module = task.module.as_str();
    let origin = task.args.origin.clone();
    if ember_modules::PLANNED.contains(&module) {
        return Error::new(origin, format!("module `{module}` is not available yet"));
    }
    if module.contains('.') {
        return Error::new(
            origin,
            format!("module `{module}` is external, and external modules are not supported yet"),
        );
    }
    let mut known: Vec<&str> = ember_modules::AVAILABLE.to_vec();
    known.extend_from_slice(ember_modules::PLANNED);
    let error = Error::new(origin, format!("unknown module `{module}`"));
    match ember_modules::args::closest(module, &known) {
        Some(near) => error.hint(format!("did you mean `{near}`?")),
        None => error,
    }
}

fn host_plan(
    inventory: &Inventory,
    path: &Path,
    play: &Play,
    host: &str,
    shapes: &[Shape<'_>],
    problems: &mut Problems,
) -> Option<HostPlan> {
    let mut vars = match scope::play_vars(inventory, host, play) {
        Ok(vars) => vars,
        Err(message) => {
            problems.add(message, Some(host));
            return None;
        }
    };
    vars.extend(builtins::for_host(inventory, host, Some(path)));
    let destination = match destination::resolve(host, &vars) {
        Ok(destination) => Some(destination),
        Err(message) => {
            problems.add(message, Some(host));
            None
        }
    };
    let templar = Templar::new(&vars);
    let mut steps = Vec::new();
    for shape in shapes {
        if let Some(step) = step(&templar, shape, host, problems) {
            steps.push(step);
        }
    }
    let destination = destination?;
    (steps.len() == shapes.len()).then(|| HostPlan {
        host: host.to_owned(),
        destination,
        steps,
    })
}

fn step(
    templar: &Templar<'_>,
    shape: &Shape<'_>,
    host: &str,
    problems: &mut Problems,
) -> Option<Step> {
    let task = shape.task;
    let secret = match task.keywords.get("secret") {
        None => false,
        Some(node) => match node.value {
            Value::Bool(flag) => flag,
            _ => {
                problems.error(
                    &Error::new(node.origin.clone(), "`secret` must be true or false"),
                    None,
                );
                return None;
            }
        },
    };
    let name = match shape.name {
        Some(name) => render_name(templar, name, &task.origin, host, problems)?,
        None => task.module.clone(),
    };
    if !ember_modules::AVAILABLE.contains(&task.module.as_str()) {
        return None;
    }
    let rendered = match templar.render(&task.args) {
        Ok(Some(node)) => node,
        Ok(None) => Node {
            value: Value::Map(Map::new()),
            tag: None,
            origin: task.args.origin.clone(),
        },
        Err(error) => {
            problems.error(&error, Some(host));
            return None;
        }
    };
    match ember_modules::prepare(&task.module, &rendered) {
        Ok(args) => Some(Step {
            title: shape.name.unwrap_or(&task.module).to_owned(),
            name,
            origin: task.origin.clone(),
            module: task.module.clone(),
            args,
            secret,
        }),
        Err(error) => {
            problems.error(&error, Some(host));
            None
        }
    }
}

fn render_name(
    templar: &Templar<'_>,
    name: &str,
    origin: &Origin,
    host: &str,
    problems: &mut Problems,
) -> Option<String> {
    if !ember_template::has_template(name) {
        return Some(name.to_owned());
    }
    let node = Node {
        value: Value::Str(name.to_owned()),
        tag: None,
        origin: origin.clone(),
    };
    match templar.render(&node) {
        Ok(Some(Node {
            value: Value::Str(text),
            ..
        })) => Some(text),
        Ok(Some(_) | None) => Some(name.to_owned()),
        Err(error) => {
            problems.error(&error, Some(host));
            None
        }
    }
}
