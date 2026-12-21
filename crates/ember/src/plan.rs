use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use ember_inventory::Inventory;
use ember_model::{Error, Map, Node, Origin, Shape, Value};
use ember_playbook::{Block, ModuleTask, Play, Task};
use ember_template::Templar;

use crate::connection::Destination;
use crate::{builtins, destination, scope};

const NOT_YET: &[&str] = &[
    "notify",
    "until",
    "retries",
    "delay",
    "become",
    "become_user",
    "check_mode",
    "environment",
    "delegate_to",
    "run_once",
    "vars",
    "any_errors_fatal",
    "listen",
];

#[derive(Debug)]
pub struct Plan {
    pub plays: Vec<PlayPlan>,
}

#[derive(Debug)]
pub struct PlayPlan {
    pub name: String,
    pub steps: Vec<Step>,
    pub hosts: Vec<HostPlan>,
}

#[derive(Debug)]
pub struct HostPlan {
    pub host: String,
    pub destination: Destination,
    pub vars: Map,
}

#[derive(Debug)]
pub struct Step {
    pub root: PathBuf,
    pub title: String,
    pub name: Option<Node>,
    pub origin: Origin,
    pub module: String,
    pub args: Node,
    pub when: Vec<Node>,
    pub items: Option<Node>,
    pub loop_var: String,
    pub index_var: Option<String>,
    pub label: Option<Node>,
    pub register: Option<String>,
    pub changed_when: Vec<Node>,
    pub failed_when: Vec<Node>,
    pub ignore_errors: bool,
    pub secret: bool,
}

impl Step {
    pub fn result_shape(&self) -> Shape {
        let shape = ember_modules::shape(&self.module);
        if self.items.is_none() {
            return shape;
        }
        let mut item = vec![(self.loop_var.clone(), Shape::Unknown)];
        if let Some(index) = &self.index_var {
            item.push((index.clone(), Shape::Unknown));
        }
        Shape::map([
            ("changed", Shape::Unknown),
            ("failed", Shape::Unknown),
            ("skipped", Shape::Unknown),
            ("msg", Shape::Unknown),
            ("results", Shape::List(Box::new(shape.with(item)))),
        ])
    }
}

impl Plan {
    pub fn tasks(&self) -> usize {
        self.plays.iter().map(|play| play.steps.len()).sum()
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
    let mut registered = HashMap::new();
    for play in &playbook.plays {
        if let Some(plan) = play_plan(inventory, path, play, &mut registered, &mut problems) {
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
    registered: &mut HashMap<String, Vec<(String, Shape)>>,
    problems: &mut Problems,
) -> Option<PlayPlan> {
    let name = play.name.clone().unwrap_or_else(|| play.hosts.join(", "));
    for (key, value) in &play.keywords {
        if key != "tags" {
            problems.error(&not_yet(key, value), None);
        }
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
    let root = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let mut steps = Vec::new();
    collect(&root, &play.pre_tasks, &[], &mut steps, problems);
    for role in play.roles.iter().filter(|role| !role.imported) {
        let mut when = Vec::new();
        for (key, value) in &role.keywords {
            match key.as_str() {
                "when" => match conditions(value) {
                    Ok(found) => when.extend(found),
                    Err(error) => problems.error(&error, None),
                },
                "tags" => {}
                _ => problems.error(&not_yet(key, value), None),
            }
        }
        collect(&root, &role.tasks, &when, &mut steps, problems);
    }
    collect(&root, &play.tasks, &[], &mut steps, problems);
    collect(&root, &play.post_tasks, &[], &mut steps, problems);
    let mut host_plans = Vec::new();
    for host in hosts {
        let shapes = registered.entry(host.to_owned()).or_default();
        if let Some(plan) = host_plan(inventory, path, play, host, &steps, shapes, problems) {
            host_plans.push(plan);
        }
    }
    Some(PlayPlan {
        name,
        steps,
        hosts: host_plans,
    })
}

fn collect(
    root: &Path,
    tasks: &[Task],
    inherited: &[Node],
    steps: &mut Vec<Step>,
    problems: &mut Problems,
) {
    for task in tasks {
        match task {
            Task::Module(task) => {
                if !ember_modules::AVAILABLE.contains(&task.module.as_str()) {
                    problems.error(&unavailable(task), None);
                }
                match step(root, task, inherited) {
                    Ok(step) => steps.push(step),
                    Err(errors) => {
                        for error in errors {
                            problems.error(&error, None);
                        }
                    }
                }
            }
            Task::Block(block) => {
                let mut when = inherited.to_vec();
                block_checks(block, &mut when, problems);
                collect(root, &block.block, &when, steps, problems);
            }
        }
    }
}

fn block_checks(block: &Block, when: &mut Vec<Node>, problems: &mut Problems) {
    for (key, value) in &block.keywords {
        match key.as_str() {
            "when" => match conditions(value) {
                Ok(found) => when.extend(found),
                Err(error) => problems.error(&error, None),
            },
            "tags" => {}
            _ => problems.error(&not_yet(key, value), None),
        }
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

fn step(root: &Path, task: &ModuleTask, inherited: &[Node]) -> Result<Step, Vec<Error>> {
    let mut errors = Vec::new();
    let mut step = Step {
        root: root.to_path_buf(),
        title: task.name.clone().unwrap_or_else(|| task.module.clone()),
        name: task.name.as_ref().map(|name| Node {
            value: Value::Str(name.clone()),
            tag: None,
            origin: task.origin.clone(),
        }),
        origin: task.origin.clone(),
        module: task.module.clone(),
        args: task.args.clone(),
        when: inherited.to_vec(),
        items: None,
        loop_var: "item".to_owned(),
        index_var: None,
        label: None,
        register: None,
        changed_when: Vec::new(),
        failed_when: Vec::new(),
        ignore_errors: false,
        secret: false,
    };
    for (key, value) in &task.keywords {
        let result = match key.as_str() {
            "when" => conditions(value).map(|found| step.when.extend(found)),
            "changed_when" => conditions(value).map(|found| step.changed_when = found),
            "failed_when" => conditions(value).map(|found| step.failed_when = found),
            "loop" => {
                step.items = Some(value.clone());
                Ok(())
            }
            "loop_control" => loop_control(value, &mut step),
            "register" => identifier(value, "register").map(|name| step.register = Some(name)),
            "ignore_errors" => flag(value, "ignore_errors").map(|on| step.ignore_errors = on),
            "secret" => flag(value, "secret").map(|on| step.secret = on),
            "tags" => Ok(()),
            _ => Err(not_yet(key, value)),
        };
        if let Err(error) = result {
            errors.push(error);
        }
    }
    if step.items.is_none() {
        if let Some(control) = task.keywords.get("loop_control") {
            errors.push(Error::new(
                control.origin.clone(),
                "`loop_control` needs `loop`",
            ));
        }
    }
    if let Some(register) = &step.register {
        if builtins::NAMES.contains(&register.as_str()) || *register == step.loop_var {
            if let Some(node) = task.keywords.get("register") {
                errors.push(Error::new(
                    node.origin.clone(),
                    format!("`{register}` cannot be registered: the name is taken"),
                ));
            }
        }
    }
    if errors.is_empty() {
        Ok(step)
    } else {
        Err(errors)
    }
}

fn loop_control(node: &Node, step: &mut Step) -> Result<(), Error> {
    let Value::Map(entries) = &node.value else {
        return Err(Error::new(
            node.origin.clone(),
            "`loop_control` must be a map",
        ));
    };
    for (key, value) in entries {
        match key.as_str() {
            "loop_var" => step.loop_var = identifier(value, "loop_var")?,
            "index_var" => step.index_var = Some(identifier(value, "index_var")?),
            "label" => step.label = Some(value.clone()),
            other => {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("`loop_control.{other}` is not supported yet"),
                ));
            }
        }
    }
    Ok(())
}

fn conditions(node: &Node) -> Result<Vec<Node>, Error> {
    match &node.value {
        Value::Bool(_) | Value::Str(_) => Ok(vec![node.clone()]),
        Value::List(items) => {
            for item in items {
                if !matches!(item.value, Value::Bool(_) | Value::Str(_)) {
                    return Err(Error::new(
                        item.origin.clone(),
                        "a condition must be an expression or true or false",
                    ));
                }
            }
            Ok(items.clone())
        }
        _ => Err(Error::new(
            node.origin.clone(),
            "a condition must be an expression, true or false, or a list of them",
        )),
    }
}

fn identifier(node: &Node, key: &str) -> Result<String, Error> {
    let name = match &node.value {
        Value::Str(name) => name.clone(),
        _ => String::new(),
    };
    let mut chars = name.chars();
    let valid = chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if valid {
        Ok(name)
    } else {
        Err(Error::new(
            node.origin.clone(),
            format!("`{key}` must be a variable name such as `result`"),
        ))
    }
}

fn flag(node: &Node, key: &str) -> Result<bool, Error> {
    match node.value {
        Value::Bool(on) => Ok(on),
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{key}` must be true or false"),
        )),
    }
}

fn not_yet(key: &str, value: &Node) -> Error {
    let error = Error::new(
        value.origin.clone(),
        format!("`{key}` is not supported yet"),
    );
    if NOT_YET.contains(&key) {
        error
    } else {
        error.hint("it is not a task keyword Ember knows")
    }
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
    steps: &[Step],
    registered: &mut Vec<(String, Shape)>,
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
    let before = problems.found.len();
    {
        let templar = Templar::new(&vars);
        for (name, shape) in registered.iter() {
            templar.bind_shape(name, shape.clone());
        }
        let mut report = |error: Error| problems.error(&error, Some(host));
        for step in steps {
            check_step(&templar, step, &mut report);
            if let Some(name) = &step.register {
                let shape = step.result_shape();
                templar.bind_shape(name, shape.clone());
                registered.retain(|(known, _)| known != name);
                registered.push((name.clone(), shape));
            }
        }
    }
    let destination = destination?;
    (problems.found.len() == before).then(|| HostPlan {
        host: host.to_owned(),
        destination,
        vars,
    })
}

fn check_step(templar: &Templar<'_>, step: &Step, report: &mut impl FnMut(Error)) {
    let Some(items) = &step.items else {
        check_item(templar, step, report);
        return;
    };
    templar.forget_shapes();
    let rendered = match templar.render(items) {
        Ok(rendered) => rendered,
        Err(error) => return report(error),
    };
    if templar.used_shapes() {
        templar.bind_shape(&step.loop_var, Shape::Unknown);
        if let Some(index) = &step.index_var {
            templar.bind_shape(index, Shape::Unknown);
        }
        check_item(templar, step, report);
    } else {
        match rendered.map(|node| (node.value, node.tag)) {
            Some((Value::List(list), tag)) => {
                let secret = tag.is_some();
                for (index, item) in list.iter().enumerate() {
                    templar.bind(&step.loop_var, item, secret);
                    if let Some(name) = &step.index_var {
                        templar.bind(name, &int(index, &item.origin), false);
                    }
                    check_item(templar, step, report);
                }
            }
            None => {}
            Some(_) => report(Error::new(items.origin.clone(), "`loop` must be a list")),
        }
    }
    templar.unbind(&step.loop_var);
    if let Some(index) = &step.index_var {
        templar.unbind(index);
    }
}

pub fn int(number: usize, origin: &Origin) -> Node {
    Node {
        value: Value::Int(i64::try_from(number).unwrap_or(i64::MAX)),
        tag: None,
        origin: origin.clone(),
    }
}

fn check_item(templar: &Templar<'_>, step: &Step, report: &mut impl FnMut(Error)) {
    for condition in &step.when {
        templar.forget_shapes();
        match templar.condition(condition) {
            Ok((false, _)) if !templar.used_shapes() => return,
            Ok(_) => {}
            Err(error) => return report(error),
        }
    }
    for node in step.name.iter().chain(&step.label) {
        if let Err(error) = templar.render(node) {
            report(error);
        }
    }
    templar.forget_shapes();
    match templar.render(&step.args) {
        Ok(rendered) => {
            if !templar.used_shapes() {
                let args = rendered.unwrap_or_else(|| empty(&step.args.origin));
                if crate::transfer::handles(&step.module) {
                    if let Err(error) = crate::transfer::prepare(templar, step, &args, false) {
                        report(error);
                    }
                } else if ember_modules::AVAILABLE.contains(&step.module.as_str()) {
                    if let Err(error) = ember_modules::prepare(&step.module, &args) {
                        report(error);
                    }
                }
            }
        }
        Err(error) => report(error),
    }
    if step.changed_when.is_empty() && step.failed_when.is_empty() {
        return;
    }
    let Some(register) = &step.register else {
        for condition in step.changed_when.iter().chain(&step.failed_when) {
            if let Err(error) = templar.condition(condition) {
                report(error);
            }
        }
        return;
    };
    templar.bind_shape(register, ember_modules::shape(&step.module));
    for condition in step.changed_when.iter().chain(&step.failed_when) {
        if let Err(error) = templar.condition(condition) {
            report(error);
        }
    }
    templar.unbind(register);
}

pub fn empty(origin: &Origin) -> Node {
    Node {
        value: Value::Map(Map::new()),
        tag: None,
        origin: origin.clone(),
    }
}
