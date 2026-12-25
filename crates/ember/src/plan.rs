use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use ember_inventory::Inventory;
use ember_model::{Error, Map, Node, Origin, Shape, Tag, Value};
use ember_playbook::{Block, ModuleTask, Play, Scope, Task};
use ember_protocol::Notice;
use ember_template::Templar;

use crate::connection::Destination;
use crate::project::Project;
use crate::report;
use crate::{builtins, destination, scope};

const NOT_YET: &[&str] = &["strategy"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Body,
    Rescue,
    Always,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub id: usize,
    pub part: Part,
    pub rescue: bool,
    pub always: bool,
}

pub fn catcher(frames: &[Frame]) -> Option<(usize, bool)> {
    frames.iter().rev().find_map(|frame| match frame.part {
        Part::Body if frame.rescue || frame.always => Some((frame.id, frame.rescue)),
        Part::Rescue if frame.always => Some((frame.id, false)),
        _ => None,
    })
}

const MAX_TIMEOUT: i64 = 7 * 24 * 3600;

static FRAMES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[derive(Clone, Debug, Default)]
pub struct Inherited {
    when: Vec<Node>,
    elevate: Option<bool>,
    user: Option<Node>,
    method: Option<crate::connection::Become>,
    timeout: Option<u32>,
    frames: Vec<Frame>,
    check_mode: Option<bool>,
    environment: Map,
    tags: Vec<String>,
    defaults: Vec<Node>,
    vars: Vec<Node>,
    delegate: Option<Node>,
    run_once: bool,
    fatal: bool,
}

impl Inherited {
    fn keyword(&mut self, key: &str, value: &Node) -> Option<Result<(), Error>> {
        Some(match (key, &value.value) {
            ("become", Value::Bool(flag)) => {
                self.elevate = Some(*flag);
                Ok(())
            }
            ("become", _) => Err(Error::new(
                value.origin.clone(),
                "`become` must be true or false",
            )),
            ("become_user", Value::Str(name)) => {
                if !ember_template::has_template(name) && !crate::connection::valid_user(name) {
                    return Some(Err(Error::new(
                        value.origin.clone(),
                        format!("`{name}` is not a user name"),
                    )));
                }
                self.user = Some(value.clone());
                Ok(())
            }
            ("become_user", _) => Err(Error::new(
                value.origin.clone(),
                "`become_user` must be a user name",
            )),
            ("environment", Value::Map(entries)) => {
                for (name, entry) in entries {
                    let valid = name
                        .chars()
                        .next()
                        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
                        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                    if !valid {
                        return Some(Err(Error::new(
                            entry.origin.clone(),
                            format!("`{name}` is not an environment variable name"),
                        )));
                    }
                    if matches!(entry.value, Value::List(_) | Value::Map(_) | Value::Null) {
                        return Some(Err(Error::new(
                            entry.origin.clone(),
                            format!("the value of `{name}` must be text"),
                        )));
                    }
                    self.environment.insert(name.clone(), entry.clone());
                }
                Ok(())
            }
            ("environment", _) => Err(Error::new(
                value.origin.clone(),
                "`environment` must be a map of variable names and values",
            )),
            ("check_mode", Value::Bool(flag)) => {
                self.check_mode = Some(*flag);
                Ok(())
            }
            ("check_mode", _) => Err(Error::new(
                value.origin.clone(),
                "`check_mode` must be true or false",
            )),
            ("tags", _) => tags(value).map(|found| {
                for tag in found {
                    if !self.tags.contains(&tag) {
                        self.tags.push(tag);
                    }
                }
            }),
            ("delegate_to", Value::Str(_)) => {
                self.delegate = Some(value.clone());
                Ok(())
            }
            ("delegate_to", _) => Err(Error::new(
                value.origin.clone(),
                "`delegate_to` must be a host name",
            )),
            ("any_errors_fatal", Value::Bool(flag)) => {
                self.fatal = *flag;
                Ok(())
            }
            ("any_errors_fatal", _) => Err(Error::new(
                value.origin.clone(),
                "`any_errors_fatal` must be true or false",
            )),
            ("run_once", Value::Bool(flag)) => {
                self.run_once = *flag;
                Ok(())
            }
            ("run_once", _) => Err(Error::new(
                value.origin.clone(),
                "`run_once` must be true or false",
            )),
            ("vars", Value::Map(_)) => settable(value).map(|()| self.vars.push(value.clone())),
            ("vars", _) => Err(Error::new(
                value.origin.clone(),
                "`vars` must be a map of variable names and values",
            )),
            ("timeout", Value::Int(seconds)) if (1..=MAX_TIMEOUT).contains(seconds) => {
                self.timeout = u32::try_from(*seconds).ok();
                Ok(())
            }
            ("timeout", _) => Err(Error::new(
                value.origin.clone(),
                format!("`timeout` must be a number of seconds from 1 to {MAX_TIMEOUT}"),
            )),
            ("become_method", _) => crate::connection::Become::named(&value.value)
                .map(|method| self.method = Some(method))
                .ok_or_else(|| {
                    Error::new(
                        value.origin.clone(),
                        "`become_method` must be sudo, doas or su",
                    )
                }),
            _ => return None,
        })
    }

    fn user(&self, origin: &Origin) -> Option<Node> {
        if self.elevate != Some(true) {
            return None;
        }
        Some(self.user.clone().unwrap_or_else(|| Node {
            value: Value::Str("root".to_owned()),
            tag: None,
            origin: origin.clone(),
        }))
    }

    fn enter(&mut self, scope: &Scope) -> Result<(), Error> {
        if let Some(layer) = &scope.defaults {
            settable(layer)?;
            self.defaults.push(layer.clone());
        }
        for layer in &scope.vars {
            settable(layer)?;
            self.vars.push(layer.clone());
        }
        Ok(())
    }

    fn without_when(&self) -> Self {
        Self {
            when: Vec::new(),
            ..self.clone()
        }
    }
}

fn settable(layer: &Node) -> Result<(), Error> {
    let Value::Map(entries) = &layer.value else {
        return Ok(());
    };
    match entries
        .iter()
        .find(|(name, _)| builtins::NAMES.contains(&name.as_str()))
    {
        Some((name, entry)) => Err(Error::new(
            entry.origin.clone(),
            format!("`{name}` is set by Ember and cannot be defined"),
        )),
        None => Ok(()),
    }
}

#[derive(Debug)]
pub struct Plan {
    pub project: Project,
    pub plays: Vec<PlayPlan>,
    pub encrypted: bool,
    pub helpers: Vec<Destination>,
}

#[derive(Debug)]
pub struct PlayPlan {
    pub name: String,
    pub steps: Vec<Step>,
    pub handlers: Vec<Step>,
    pub scopes: Vec<String>,
    pub hostvars: std::sync::Arc<ember_template::Hosts>,
    pub hosts: Vec<HostPlan>,
    pub batch: usize,
    pub any_errors_fatal: bool,
    pub needs: Vec<usize>,
    pub named_needs: bool,
}

#[derive(Debug)]
pub struct HostPlan {
    pub host: String,
    pub facts: bool,
    pub users: Vec<(String, crate::connection::Become)>,
    pub destination: Destination,
    pub vars: Map,
    pub delegates: Vec<(usize, Delegate)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Meta {
    EndPlay,
    EndHost,
    Noop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delegate {
    Local,
    Host(String),
}

impl HostPlan {
    pub fn delegate(&self, step: &Step) -> Option<&Delegate> {
        self.delegates
            .iter()
            .find(|(id, _)| *id == step.id)
            .map(|(_, delegate)| delegate)
    }
}

#[derive(Debug)]
pub struct Handler {
    pub index: usize,
    pub scope: String,
    pub name: String,
    pub listen: Vec<String>,
}

impl Handler {
    pub fn notice(&self) -> Notice {
        Notice {
            scope: self.scope.clone(),
            name: self.name.clone(),
        }
    }
}

#[derive(Debug)]
pub struct Step {
    pub root: PathBuf,
    pub role: Option<String>,
    pub handler: Option<Handler>,
    pub flush: bool,
    pub run_as: Option<Node>,
    pub method: Option<crate::connection::Become>,
    pub timeout: Option<u32>,
    pub notify: Vec<(String, Origin)>,
    pub notifies: Vec<usize>,
    pub notices: Vec<Notice>,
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
    pub until: Vec<Node>,
    pub retries: u32,
    pub delay: u64,
    pub ignore_errors: bool,
    pub secret: bool,
    pub frames: Vec<Frame>,
    pub check_mode: Option<bool>,
    pub environment: Option<Node>,
    pub delegate: Option<Node>,
    pub run_once: bool,
    pub fatal: bool,
    pub meta: Option<Meta>,
    pub id: usize,
    pub external: Option<External>,
    pub tags: Vec<String>,
    pub defaults: Vec<Node>,
    pub vars: Vec<Node>,
}

#[derive(Clone, Debug)]
pub struct External {
    pub module: std::sync::Arc<ember_package::Module>,
    pub code: Option<std::sync::Arc<crate::external::Code>>,
}

#[derive(Debug, Default)]
struct Codes {
    runtime: Option<Result<ember_wasm::Runtime, String>>,
    compiled: HashMap<PathBuf, Result<std::sync::Arc<crate::external::Code>, String>>,
}

impl Codes {
    fn get(
        &mut self,
        path: &Path,
        shown: &str,
        problems: &mut Problems,
    ) -> Option<std::sync::Arc<crate::external::Code>> {
        if self.runtime.is_none() {
            let started = ember_wasm::Runtime::new();
            if let Err(message) = &started {
                problems.add(message.clone(), None);
            }
            self.runtime = Some(started);
        }
        let runtime = self.runtime.as_ref()?.as_ref().ok()?.clone();
        if let Some(found) = self.compiled.get(path) {
            return found.as_ref().ok().cloned();
        }
        let compiled = std::fs::read(path)
            .map_err(|error| {
                format!("{shown}: cannot read the module code: {error}\n  hint: build the package, so its {} sits next to its {}", ember_package::CODE, ember_package::MANIFEST)
            })
            .and_then(|wasm| {
                crate::external::Code::open(runtime, path, &wasm)
                    .map(std::sync::Arc::new)
                    .map_err(|error| format!("{shown}: {error}"))
            });
        if let Err(message) = &compiled {
            problems.add(message.clone(), None);
        }
        let code = compiled.as_ref().ok().cloned();
        self.compiled.insert(path.to_path_buf(), compiled);
        code
    }
}

impl Step {
    pub fn item_shape(&self) -> Shape {
        let shape = match &self.external {
            Some(external) => ember_modules::external_shape(external.module.shape()),
            None => ember_modules::shape(&self.module),
        };
        if self.until.is_empty() {
            shape
        } else {
            shape.with(vec![("attempts".to_owned(), Shape::Unknown)])
        }
    }

    pub fn result_shape(&self) -> Shape {
        let shape = self.item_shape();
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

fn roots(play: &PlayPlan) -> impl Iterator<Item = &Node> {
    let shared = play.hostvars.values().flat_map(|vars| vars.values());
    let own = play.hosts.iter().flat_map(|host| host.vars.values());
    let args = play.steps.iter().chain(&play.handlers).flat_map(|step| {
        std::iter::once(&step.args)
            .chain(&step.defaults)
            .chain(&step.vars)
    });
    shared.chain(own).chain(args)
}

fn sealed(node: &Node, found: &mut impl FnMut(&Node, &str)) {
    match &node.value {
        Value::Str(text) if node.tag == Some(Tag::Encrypted) => found(node, text),
        Value::List(items) => items.iter().for_each(|item| sealed(item, found)),
        Value::Map(entries) => entries.values().for_each(|entry| sealed(entry, found)),
        _ => {}
    }
}

fn open(node: &mut Node, unlocked: &crate::secrets::Unlocked) -> Result<(), String> {
    match &mut node.value {
        Value::Str(text) if node.tag == Some(Tag::Encrypted) => {
            *text = unlocked
                .decrypt(text)
                .map_err(|error| format!("{}: {error}", node.origin))?;
            node.tag = Some(Tag::Decrypted);
        }
        Value::List(items) => {
            for item in items {
                open(item, unlocked)?;
            }
        }
        Value::Map(entries) => {
            for entry in entries.values_mut() {
                open(entry, unlocked)?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[derive(Debug, Default)]
pub struct Problems {
    found: BTreeMap<String, Vec<String>>,
}

impl Problems {
    fn add(&mut self, message: String, host: Option<&str>) {
        let hosts = self.found.entry(message).or_default();
        if let Some(host) = host
            && !hosts.iter().any(|known| known == host)
        {
            hosts.push(host.to_owned());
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

#[derive(Debug, Default)]
pub struct Selection {
    pub limit: Vec<String>,
    pub tags: Vec<String>,
    pub skip_tags: Vec<String>,
    pub start_at: Option<String>,
}

const ALWAYS: &str = "always";
const NEVER: &str = "never";

impl Selection {
    fn runs(&self, step: &Step) -> bool {
        let named = |list: &[String]| step.tags.iter().any(|tag| list.contains(tag));
        if step.flush {
            return true;
        }
        if named(&self.skip_tags) {
            return false;
        }
        if step.tags.iter().any(|tag| tag == NEVER) && !named(&self.tags) {
            return false;
        }
        self.tags.is_empty() || named(&self.tags) || step.tags.iter().any(|tag| tag == ALWAYS)
    }
}

pub fn build(
    inventory: &Inventory,
    path: &Path,
    project: Project,
    selection: &Selection,
    unlocked: Option<&crate::secrets::Unlocked>,
) -> Result<Plan, Problems> {
    let mut problems = Problems::default();
    let unknown = inventory.unknown(&selection.limit);
    for (name, near) in &unknown {
        problems.add(
            pattern_problem(&format!("`{name}` in `--limit`"), *near),
            None,
        );
    }
    if !unknown.is_empty() {
        return Err(problems);
    }
    let limited: Option<Vec<&str>> =
        (!selection.limit.is_empty()).then(|| inventory.matching(&selection.limit));
    if limited.as_ref().is_some_and(Vec::is_empty) {
        problems.add(
            format!("`--limit {}` matches no hosts", selection.limit.join(",")),
            None,
        );
        return Err(problems);
    }
    let playbook = match ember_playbook::load(path) {
        Ok(playbook) => playbook,
        Err(error) => {
            problems.error(&error, None);
            return Err(problems);
        }
    };
    let mut plays = Vec::new();
    let mut registered = HashMap::new();
    let order = order(&playbook.plays, &mut problems);
    let mut table = host_table(inventory, path);
    if let Some(unlocked) = unlocked {
        for vars in table.values_mut() {
            for node in std::sync::Arc::make_mut(vars).values_mut() {
                if let Err(message) = open(node, unlocked) {
                    problems.add(message, None);
                }
            }
        }
    }
    let hostvars = std::sync::Arc::new(table);
    let mut codes = Codes::default();
    let mut tagged = std::collections::BTreeSet::new();
    let start = Start {
        started: std::cell::Cell::new(selection.start_at.is_none()),
        titles: std::cell::RefCell::default(),
    };
    let shared = Shared {
        inventory,
        path,
        hostvars: &hostvars,
        project: &project,
        selection,
        limited: limited.as_deref(),
        unlocked,
        start: &start,
        order: &order,
    };
    let mut kept: Vec<Option<usize>> = Vec::new();
    let mut effective: Vec<Vec<usize>> = Vec::new();
    for (index, play) in playbook.plays.iter().enumerate() {
        let mut needs = Vec::new();
        for &needed in order.needs.get(index).into_iter().flatten() {
            let found = match kept.get(needed).copied().flatten() {
                Some(at) => vec![at],
                None => effective.get(needed).cloned().unwrap_or_default(),
            };
            for at in found {
                if !needs.contains(&at) {
                    needs.push(at);
                }
            }
        }
        let planned = play_plan(
            &shared,
            &mut codes,
            (index, play),
            &mut registered,
            &mut tagged,
            &mut problems,
        );
        kept.push(planned.map(|mut plan| {
            plan.needs.clone_from(&needs);
            plays.push(plan);
            plays.len() - 1
        }));
        effective.push(needs);
    }
    if let (Some(wanted), false) = (&selection.start_at, shared.start.started.get()) {
        let titles = shared.start.titles.borrow();
        let known: Vec<&str> = titles.iter().map(String::as_str).collect();
        let message = format!("`--start-at-task`: no task is named `{wanted}`");
        problems.add(
            match ember_model::closest(wanted, &known) {
                Some(near) => format!("{message}\n  hint: did you mean `{near}`?"),
                None => message,
            },
            None,
        );
    }
    for wanted in selection.tags.iter().chain(&selection.skip_tags) {
        if !tagged.contains(wanted) && wanted != ALWAYS && wanted != NEVER {
            let known: Vec<&str> = tagged.iter().map(String::as_str).collect();
            let message = format!("no task has the tag `{wanted}`");
            problems.add(
                match ember_model::closest(wanted, &known) {
                    Some(near) => format!("{message}\n  hint: did you mean `{near}`?"),
                    None => message,
                },
                None,
            );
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
    let mut encrypted = false;
    for play in &plays {
        for root in roots(play) {
            sealed(root, &mut |node, text| {
                encrypted = true;
                if project.secrets.is_none() {
                    problems.error(
                        &Error::new(
                            node.origin.clone(),
                            "this value is encrypted, but ember.yml has no `secrets`",
                        )
                        .hint("set up the project key with `ember secrets init`"),
                        None,
                    );
                } else if !crate::secrets::well_formed(text) {
                    problems.error(
                        &Error::new(node.origin.clone(), "this is not an encrypted value")
                            .hint("encrypt a value with `ember encrypt` and paste what it prints"),
                        None,
                    );
                }
            });
        }
    }
    let mut helpers: Vec<Destination> = Vec::new();
    for play in &plays {
        for planned in &play.hosts {
            for (_, delegate) in &planned.delegates {
                let Delegate::Host(name) = delegate else {
                    continue;
                };
                let known = plays
                    .iter()
                    .flat_map(|play| &play.hosts)
                    .any(|planned| planned.host == *name)
                    || helpers.iter().any(|helper| helper.name == *name);
                if known {
                    continue;
                }
                match destination::for_host(inventory, name) {
                    Ok(destination) => helpers.push(destination),
                    Err(message) => problems.add(message, Some(name)),
                }
            }
        }
    }
    if problems.is_empty() {
        Ok(Plan {
            project,
            plays,
            encrypted,
            helpers,
        })
    } else {
        Err(problems)
    }
}

#[derive(Clone, Copy)]
struct Shared<'a> {
    inventory: &'a Inventory,
    path: &'a Path,
    hostvars: &'a std::sync::Arc<ember_template::Hosts>,
    project: &'a Project,
    selection: &'a Selection,
    limited: Option<&'a [&'a str]>,
    unlocked: Option<&'a crate::secrets::Unlocked>,
    start: &'a Start,
    order: &'a Order,
}

#[derive(Debug, Default)]
struct Order {
    needs: Vec<Vec<usize>>,
    ancestors: Vec<Vec<bool>>,
    names: Vec<String>,
}

type Registry = HashMap<String, Vec<(String, Shape, usize)>>;

fn order(plays: &[Play], problems: &mut Problems) -> Order {
    let mut order = Order::default();
    for (index, play) in plays.iter().enumerate() {
        order
            .names
            .push(play.name.clone().unwrap_or_else(|| play.hosts.join(", ")));
        let mut needs = Vec::new();
        match &play.needs {
            None => needs.extend(index.checked_sub(1)),
            Some(named) => {
                for (wanted, origin) in named {
                    let earlier: Vec<usize> = plays
                        .iter()
                        .take(index)
                        .enumerate()
                        .filter(|(_, other)| other.name.as_deref() == Some(wanted.as_str()))
                        .map(|(at, _)| at)
                        .collect();
                    match earlier.as_slice() {
                        [at] => needs.push(*at),
                        [] => problems.add(need_problem(plays, index, wanted, origin), None),
                        _ => problems.add(
                            format!(
                                "{origin}: {} earlier plays are named `{wanted}`, so `needs` cannot tell them apart",
                                earlier.len()
                            ),
                            None,
                        ),
                    }
                }
            }
        }
        let mut ancestors = vec![false; plays.len()];
        for &needed in &needs {
            if let Some(flag) = ancestors.get_mut(needed) {
                *flag = true;
            }
            for (at, inherited) in order
                .ancestors
                .get(needed)
                .into_iter()
                .flatten()
                .enumerate()
            {
                if *inherited && let Some(flag) = ancestors.get_mut(at) {
                    *flag = true;
                }
            }
        }
        order.needs.push(needs);
        order.ancestors.push(ancestors);
    }
    order
}

fn need_problem(plays: &[Play], index: usize, wanted: &str, origin: &Origin) -> String {
    let later = plays
        .iter()
        .skip(index)
        .any(|other| other.name.as_deref() == Some(wanted));
    if later {
        return format!(
            "{origin}: `needs` names `{wanted}`, which does not run before this play\n  hint: a play can need only plays above it"
        );
    }
    let known: Vec<&str> = plays
        .iter()
        .take(index)
        .filter_map(|other| other.name.as_deref())
        .collect();
    let message = format!("{origin}: `needs` names `{wanted}`, and no play above has that name");
    match ember_model::closest(wanted, &known) {
        Some(near) => format!("{message}\n  hint: did you mean `{near}`?"),
        None => message,
    }
}

#[derive(Default)]
struct Start {
    started: std::cell::Cell<bool>,
    titles: std::cell::RefCell<Vec<String>>,
}

fn play_plan(
    shared: &Shared<'_>,
    codes: &mut Codes,
    (index, play): (usize, &Play),
    registered: &mut Registry,
    tagged: &mut std::collections::BTreeSet<String>,
    problems: &mut Problems,
) -> Option<PlayPlan> {
    let Shared {
        inventory,
        path,
        hostvars,
        project,
        selection,
        limited,
        unlocked,
        start,
        order,
    } = *shared;
    let name = play.name.clone().unwrap_or_else(|| play.hosts.join(", "));
    let mut inherited = Inherited::default();
    let mut serial = None;
    let mut any_errors_fatal = false;
    for (key, value) in &play.keywords {
        let found = match key.as_str() {
            "serial" => batch_size(value).map(|size| serial = Some(size)),
            "any_errors_fatal" => flag(value, key).map(|on| any_errors_fatal = on),
            _ => match inherited.keyword(key, value) {
                Some(result) => result,
                None => Err(not_yet(key, value)),
            },
        };
        if let Err(error) = found {
            problems.error(&error, None);
        }
    }
    let unknown = inventory.unknown(&play.hosts);
    for (name, near) in &unknown {
        problems.add(
            pattern_problem(&format!("{}: `{name}` in `hosts`", play.origin), *near),
            None,
        );
    }
    let mut hosts = inventory.matching(&play.hosts);
    if hosts.is_empty() && unknown.is_empty() {
        problems.add(
            format!("{}: play `{name}` matches no hosts", play.origin),
            None,
        );
    }
    if let Some(limited) = limited {
        hosts.retain(|host| limited.contains(host));
    }
    let limited_away = limited.is_some() && hosts.is_empty();
    let root = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let mut steps = Vec::new();
    collect(&root, &play.pre_tasks, &inherited, &mut steps, problems);
    let mut role_privileges: Vec<(String, Inherited)> = Vec::new();
    for role in play.roles.iter().filter(|role| !role.imported) {
        let mut entry = inherited.clone();
        if let Err(error) = entry.enter(&role.scope()) {
            problems.error(&error, None);
        }
        for (key, value) in &role.keywords {
            match entry.keyword(key, value) {
                Some(Ok(())) => continue,
                Some(Err(error)) => {
                    problems.error(&error, None);
                    continue;
                }
                None => {}
            }
            match key.as_str() {
                "when" => match conditions(value) {
                    Ok(found) => entry.when.extend(found),
                    Err(error) => problems.error(&error, None),
                },
                _ => problems.error(&not_yet(key, value), None),
            }
        }
        collect(&root, &role.tasks, &entry, &mut steps, problems);
        if !role_privileges.iter().any(|(name, _)| *name == role.name) {
            role_privileges.push((role.name.clone(), entry.without_when()));
        }
    }
    collect(&root, &play.tasks, &inherited, &mut steps, problems);
    collect(&root, &play.post_tasks, &inherited, &mut steps, problems);
    let file = root.join(&*play.origin.file);
    let file = file
        .canonicalize()
        .ok()
        .and_then(|file| {
            file.strip_prefix(&project.root)
                .ok()
                .map(|relative| relative.display().to_string())
        })
        .unwrap_or_else(|| play.origin.file.to_string());
    let playbook = format!("playbook/{file}");
    let mut scopes = vec![playbook.clone()];
    for role in &play.roles {
        let scope = format!("role/{}", role.name);
        if !scopes.contains(&scope) {
            scopes.push(scope);
        }
    }
    let mut handlers = handlers(
        &root,
        play,
        &playbook,
        &inherited.without_when(),
        &role_privileges,
        problems,
    );
    for step in steps.iter().chain(&handlers) {
        tagged.extend(step.tags.iter().cloned());
    }
    steps.retain(|step| selection.runs(step));
    if let (Some(wanted), false) = (&selection.start_at, start.started.get()) {
        match steps
            .iter()
            .position(|step| !step.flush && step.title == *wanted)
        {
            Some(first) => {
                steps.drain(..first);
                start.started.set(true);
            }
            None => {
                start.titles.borrow_mut().extend(
                    steps
                        .iter()
                        .filter(|step| !step.flush)
                        .map(|step| step.title.clone()),
                );
                steps.clear();
            }
        }
    }
    if limited_away || steps.iter().all(|step| step.flush) {
        return None;
    }
    notifications(&mut steps, &mut handlers, problems);
    for step in steps.iter_mut().chain(handlers.iter_mut()) {
        if step.module.contains('.') {
            match project.modules.resolve(&step.module, &step.args.origin) {
                Ok(found) => {
                    let shown = found
                        .code
                        .strip_prefix(&project.root)
                        .unwrap_or(&found.code)
                        .display()
                        .to_string();
                    step.external = Some(External {
                        module: found.module,
                        code: codes.get(&found.code, &shown, problems),
                    });
                }
                Err(error) => problems.error(&error, None),
            }
        }
    }
    for (id, step) in steps.iter_mut().chain(handlers.iter_mut()).enumerate() {
        step.id = id;
        if let Some(node) = &step.delegate
            && let Value::Str(target) = &node.value
            && !ember_template::has_template(target)
        {
            for error in delegation(step, target, node) {
                problems.error(&error, None);
            }
        }
    }
    if let Some(unlocked) = unlocked {
        for step in steps.iter_mut().chain(handlers.iter_mut()) {
            for layer in step.defaults.iter_mut().chain(&mut step.vars) {
                if let Err(message) = open(layer, unlocked) {
                    problems.add(message, None);
                }
            }
            if let Err(message) = open(&mut step.args, unlocked) {
                problems.add(message, None);
            }
        }
    }
    let mut host_plans = Vec::new();
    let all: Vec<&Step> = steps.iter().chain(&handlers).collect();
    let written: Vec<String> = all
        .iter()
        .flat_map(|step| set_names(step).into_iter().chain(step.register.clone()))
        .collect();
    let ancestors = order.ancestors.get(index).map_or(&[][..], Vec::as_slice);
    for host in hosts {
        let entries = registered.entry(host.to_owned()).or_default();
        let mut shapes = Vec::new();
        let mut hidden = Vec::new();
        for (name, shape, from) in entries.iter() {
            if ancestors.get(*from).copied().unwrap_or(false) {
                shapes.push((name.clone(), shape.clone()));
            } else {
                let source = order.names.get(*from).map_or("", String::as_str);
                hidden.push((
                    name.clone(),
                    format!("`{name}` is set in play `{source}`, which this play does not need; add it to `needs`"),
                ));
            }
        }
        let planned = host_plan(shared, play, host, &all, &mut shapes, &hidden, problems);
        for (name, shape) in shapes {
            if written.contains(&name) {
                entries.retain(|(known, _, _)| *known != name);
                entries.push((name, shape, index));
            }
        }
        if let Some(plan) = planned {
            host_plans.push(plan);
        }
    }
    let batch = match serial {
        Some(Serial::Hosts(count)) => count,
        Some(Serial::Percent(percent)) => (host_plans.len() * percent / 100).max(1),
        None => host_plans.len(),
    };
    Some(PlayPlan {
        name,
        steps,
        handlers,
        scopes,
        hostvars: std::sync::Arc::clone(hostvars),
        hosts: host_plans,
        batch,
        any_errors_fatal,
        needs: Vec::new(),
        named_needs: play.needs.is_some(),
    })
}

enum Serial {
    Hosts(usize),
    Percent(usize),
}

fn batch_size(node: &Node) -> Result<Serial, Error> {
    let found = match &node.value {
        Value::Int(count) => usize::try_from(*count)
            .ok()
            .filter(|count| *count > 0)
            .map(Serial::Hosts),
        Value::Str(text) => text
            .strip_suffix('%')
            .and_then(|number| number.trim().parse::<usize>().ok())
            .filter(|percent| (1..=100).contains(percent))
            .map(Serial::Percent),
        _ => None,
    };
    found.ok_or_else(|| {
        Error::new(
            node.origin.clone(),
            "`serial` must be a number of hosts or a percentage such as `25%`",
        )
    })
}

fn collect(
    root: &Path,
    tasks: &[Task],
    inherited: &Inherited,
    steps: &mut Vec<Step>,
    problems: &mut Problems,
) {
    for task in tasks {
        match task {
            Task::Module(task) => {
                if !task.module.contains('.')
                    && !CONTROLLER.contains(&task.module.as_str())
                    && !ember_modules::AVAILABLE.contains(&task.module.as_str())
                {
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
                let mut inner = inherited.clone();
                if let Some(scope) = &block.scope
                    && let Err(error) = inner.enter(scope)
                {
                    problems.error(&error, None);
                }
                block_checks(block, &mut inner, problems);
                if block.rescue.is_empty() && block.always.is_empty() {
                    collect(root, &block.block, &inner, steps, problems);
                    continue;
                }
                let id = FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                for (part, tasks) in [
                    (Part::Body, &block.block),
                    (Part::Rescue, &block.rescue),
                    (Part::Always, &block.always),
                ] {
                    let mut framed = inner.clone();
                    framed.frames.push(Frame {
                        id,
                        part,
                        rescue: !block.rescue.is_empty(),
                        always: !block.always.is_empty(),
                    });
                    collect(root, tasks, &framed, steps, problems);
                }
            }
        }
    }
}

fn block_checks(block: &Block, inherited: &mut Inherited, problems: &mut Problems) {
    for (key, value) in &block.keywords {
        match inherited.keyword(key, value) {
            Some(Ok(())) => continue,
            Some(Err(error)) => {
                problems.error(&error, None);
                continue;
            }
            None => {}
        }
        match key.as_str() {
            "when" => match conditions(value) {
                Ok(found) => inherited.when.extend(found),
                Err(error) => problems.error(&error, None),
            },
            _ => problems.error(&not_yet(key, value), None),
        }
    }
}

fn step(root: &Path, task: &ModuleTask, inherited: &Inherited) -> Result<Step, Vec<Error>> {
    let mut errors = Vec::new();
    let mut privilege = inherited.clone();
    let mut step = Step {
        root: root.to_path_buf(),
        role: role_of(&task.origin),
        handler: None,
        flush: false,
        run_as: None,
        method: None,
        timeout: None,
        notify: Vec::new(),
        notifies: Vec::new(),
        notices: Vec::new(),
        title: task.name.clone().unwrap_or_else(|| task.module.clone()),
        name: task.name.as_ref().map(|name| Node {
            value: Value::Str(name.clone()),
            tag: None,
            origin: task.origin.clone(),
        }),
        origin: task.origin.clone(),
        module: task.module.clone(),
        args: task.args.clone(),
        when: inherited.when.clone(),
        items: None,
        loop_var: "item".to_owned(),
        index_var: None,
        label: None,
        register: None,
        changed_when: Vec::new(),
        failed_when: Vec::new(),
        until: Vec::new(),
        retries: 3,
        delay: 5,
        ignore_errors: false,
        secret: false,
        frames: inherited.frames.clone(),
        check_mode: None,
        environment: None,
        delegate: None,
        run_once: false,
        fatal: false,
        meta: None,
        id: 0,
        external: None,
        tags: Vec::new(),
        defaults: Vec::new(),
        vars: Vec::new(),
    };
    let mut retrying = None;
    for (key, value) in &task.keywords {
        if let Some(result) = privilege.keyword(key, value) {
            if let Err(error) = result {
                errors.push(error);
            }
            continue;
        }
        let result = match key.as_str() {
            "when" => conditions(value).map(|found| step.when.extend(found)),
            "changed_when" => conditions(value).map(|found| step.changed_when = found),
            "failed_when" => conditions(value).map(|found| step.failed_when = found),
            "until" => conditions(value).map(|found| step.until = found),
            "retries" => count(value, "retries", 100).map(|found| {
                step.retries = u32::try_from(found).unwrap_or(100);
                retrying.get_or_insert(value.origin.clone());
            }),
            "delay" => count(value, "delay", 3600).map(|found| {
                step.delay = found;
                retrying.get_or_insert(value.origin.clone());
            }),
            "loop" => {
                step.items = Some(value.clone());
                Ok(())
            }
            "loop_control" => loop_control(value, &mut step),
            "register" => identifier(value, "register").map(|name| step.register = Some(name)),
            "ignore_errors" => flag(value, "ignore_errors").map(|on| step.ignore_errors = on),
            "secret" => flag(value, "secret").map(|on| step.secret = on),
            "notify" => names(value).map(|found| step.notify = found),
            "listen" => Ok(()),
            _ => Err(not_yet(key, value)),
        };
        if let Err(error) = result {
            errors.push(error);
        }
    }
    if let (Some(origin), true) = (&retrying, step.until.is_empty()) {
        errors.push(Error::new(
            origin.clone(),
            "`retries` and `delay` only work together with `until`",
        ));
    }
    if let (Some(first), None) = (step.until.first(), &step.register) {
        errors.push(
            Error::new(
                first.origin.clone(),
                "`until` checks the task's result, so the task needs `register`",
            )
            .hint("add `register: result` and write the condition as `result.…`"),
        );
    }
    if sets_facts(&task.module) {
        match &task.args.value {
            Value::Map(entries) if !entries.is_empty() => {
                for (name, value) in entries {
                    let key = Node {
                        value: Value::Str(name.clone()),
                        tag: None,
                        origin: value.origin.clone(),
                    };
                    if name == "cacheable" {
                        errors.push(Error::new(
                            value.origin.clone(),
                            "`cacheable` is not supported: values from `set_fact` last until the run ends",
                        ));
                    } else if builtins::NAMES.contains(&name.as_str()) {
                        errors.push(Error::new(
                            value.origin.clone(),
                            format!("`{name}` is set by Ember and cannot be set"),
                        ));
                    } else if let Err(error) = identifier(&key, "set_fact") {
                        errors.push(Error::new(
                            error.origin,
                            format!("`{name}` is not a variable name"),
                        ));
                    }
                }
            }
            _ => errors.push(Error::new(
                task.args.origin.clone(),
                "`set_fact` takes a map of variable names and values",
            )),
        }
    }
    if ACTIONS.contains(&task.module.as_str())
        && let Err(error) = action_args(&task.module, &task.args)
    {
        errors.push(error);
    }
    if task.module == META {
        match &task.args.value {
            Value::Str(action) if action == "flush_handlers" => step.flush = true,
            Value::Str(action) if action == "end_play" => step.meta = Some(Meta::EndPlay),
            Value::Str(action) if action == "end_host" => step.meta = Some(Meta::EndHost),
            Value::Str(action) if action == "noop" => step.meta = Some(Meta::Noop),
            Value::Str(action) => errors.push(Error::new(
                task.args.origin.clone(),
                format!("`meta: {action}` is not supported yet"),
            )),
            _ => errors.push(Error::new(
                task.args.origin.clone(),
                "`meta` takes an action such as `flush_handlers`",
            )),
        }
    }
    if step.items.is_none()
        && let Some(control) = task.keywords.get("loop_control")
    {
        errors.push(Error::new(
            control.origin.clone(),
            "`loop_control` needs `loop`",
        ));
    }
    if let Some(register) = &step.register
        && (builtins::NAMES.contains(&register.as_str()) || *register == step.loop_var)
        && let Some(node) = task.keywords.get("register")
    {
        errors.push(Error::new(
            node.origin.clone(),
            format!("`{register}` cannot be registered: the name is taken"),
        ));
    }
    step.run_as = privilege.user(&task.origin);
    step.method = privilege.method;
    step.timeout = privilege.timeout;
    step.check_mode = privilege.check_mode;
    step.tags = privilege.tags.clone();
    step.defaults = privilege.defaults.clone();
    step.vars = privilege.vars.clone();
    step.delegate = privilege.delegate.clone();
    step.run_once = privilege.run_once;
    step.fatal = privilege.fatal;
    if let Some(own) = task.keywords.get("environment")
        && !ember_modules::command::RUNNERS.contains(&task.module.as_str())
    {
        errors.push(Error::new(
            own.origin.clone(),
            format!(
                "`environment` only applies to `command` and `shell`, not `{}`",
                task.module
            ),
        ));
    }
    if ember_modules::command::RUNNERS.contains(&task.module.as_str())
        && !privilege.environment.is_empty()
    {
        step.environment = Some(Node {
            value: Value::Map(privilege.environment.clone()),
            tag: None,
            origin: task.origin.clone(),
        });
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

fn tags(node: &Node) -> Result<Vec<String>, Error> {
    let wrong = || {
        Error::new(
            node.origin.clone(),
            "`tags` must be a tag name or a list of tag names",
        )
    };
    let texts: Vec<&str> = match &node.value {
        Value::Str(text) => vec![text.as_str()],
        Value::List(items) => items
            .iter()
            .map(|item| match &item.value {
                Value::Str(text) => Ok(text.as_str()),
                _ => Err(wrong()),
            })
            .collect::<Result<_, _>>()?,
        _ => return Err(wrong()),
    };
    let mut found = Vec::new();
    for tag in texts.iter().flat_map(|text| text.split(',')).map(str::trim) {
        if tag.is_empty() || ember_template::has_template(tag) || tag.contains(char::is_whitespace)
        {
            return Err(
                Error::new(node.origin.clone(), format!("`{tag}` is not a tag name"))
                    .hint("tags are plain names, such as `nginx` or `config`"),
            );
        }
        found.push(tag.to_owned());
    }
    Ok(found)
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

fn count(node: &Node, key: &str, most: u64) -> Result<u64, Error> {
    match node.value {
        Value::Int(number) if (0..=i64::try_from(most).unwrap_or(i64::MAX)).contains(&number) => {
            Ok(number.unsigned_abs())
        }
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{key}` must be a whole number from 0 to {most}"),
        )),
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
    let mut known: Vec<&str> = ember_modules::AVAILABLE.to_vec();
    known.extend_from_slice(CONTROLLER);
    known.extend_from_slice(ember_modules::PLANNED);
    let error = Error::new(origin, format!("unknown module `{module}`"));
    match ember_model::closest(module, &known) {
        Some(near) => error.hint(format!("did you mean `{near}`?")),
        None => error,
    }
}

#[allow(clippy::too_many_arguments)]
fn host_plan(
    shared: &Shared<'_>,
    play: &Play,
    host: &str,
    steps: &[&Step],
    registered: &mut Vec<(String, Shape)>,
    hidden: &[(String, String)],
    problems: &mut Problems,
) -> Option<HostPlan> {
    let Shared {
        inventory,
        path,
        hostvars,
        unlocked,
        ..
    } = *shared;
    let mut vars = match scope::play_vars(inventory, host, play, None) {
        Ok(vars) => vars,
        Err(message) => {
            problems.add(message, Some(host));
            return None;
        }
    };
    if let Some(unlocked) = unlocked {
        for node in vars.values_mut() {
            if let Err(message) = open(node, unlocked) {
                problems.add(message, Some(host));
            }
        }
    }
    vars.extend(builtins::for_host(inventory, host, Some(path)));
    let destination = match destination::resolve(host, &vars) {
        Ok(destination) => Some(destination),
        Err(message) => {
            problems.add(message, Some(host));
            None
        }
    };
    let before = problems.found.len();
    let deferred = std::cell::Cell::new(false);
    let facts;
    let mut users: Vec<(String, crate::connection::Become)> = Vec::new();
    let mut delegates = Vec::new();
    {
        let templar = Templar::new(&vars).with_hosts(std::sync::Arc::clone(hostvars));
        templar.bind_shape("facts", ember_modules::facts::shape());
        templar.bind_shape("check_mode", Shape::Unknown);
        for (name, shape) in registered.iter() {
            templar.bind_shape(name, shape.clone());
        }
        for (name, hint) in hidden {
            templar.hide(name, hint.clone());
        }
        let mut report = |error: Error| problems.error(&error, Some(host));
        for step in steps {
            if step.flush {
                continue;
            }
            let layered;
            let templar = match step_vars(&vars, step) {
                Ok(None) => &templar,
                Ok(Some(merged)) => {
                    layered = templar.layered(merged);
                    &layered
                }
                Err(error) => {
                    report(error);
                    continue;
                }
            };
            check_step(templar, step, &deferred, &mut report);
            if let Some(node) = &step.delegate {
                match delegate_of(templar, inventory, step, node) {
                    Ok(delegate) => delegates.push((step.id, delegate)),
                    Err(errors) => errors.into_iter().for_each(&mut report),
                }
            }
            if let Some(node) = &step.run_as {
                templar.forget_shapes();
                match templar.render(node) {
                    Ok(Some(Node {
                        value: Value::Str(name),
                        ..
                    })) if !templar.used_shapes() => {
                        if !crate::connection::valid_user(&name) {
                            report(Error::new(
                                node.origin.clone(),
                                format!("`{name}` is not a user name"),
                            ));
                        } else {
                            let method = step.method.unwrap_or_else(|| {
                                destination
                                    .as_ref()
                                    .map_or_else(Default::default, |destination| destination.switch)
                            });
                            if !users.contains(&(name.clone(), method)) {
                                users.push((name, method));
                            }
                        }
                    }
                    Ok(Some(_)) if !templar.used_shapes() => report(Error::new(
                        node.origin.clone(),
                        "`become_user` must be a user name",
                    )),
                    Ok(_) => {}
                    Err(error) => report(error),
                }
            }
            for name in set_names(step) {
                registered.retain(|(known, _)| *known != name);
                registered.push((name, Shape::Unknown));
            }
            if let Some(name) = &step.register {
                let shape = step.result_shape();
                templar.bind_shape(name, shape.clone());
                registered.retain(|(known, _)| known != name);
                registered.push((name.clone(), shape));
            }
        }
        facts = templar.used("facts") || deferred.get();
    }
    let destination = destination?;
    (problems.found.len() == before).then(|| HostPlan {
        host: host.to_owned(),
        facts,
        users,
        destination,
        vars,
        delegates,
    })
}

fn delegate_of(
    templar: &Templar<'_>,
    inventory: &Inventory,
    step: &Step,
    node: &Node,
) -> Result<Delegate, Vec<Error>> {
    templar.forget_shapes();
    let rendered = templar.render(node).map_err(|error| vec![error])?;
    let target = match rendered.map(|rendered| rendered.value) {
        _ if templar.used_shapes() => {
            return Err(vec![
                Error::new(
                    node.origin.clone(),
                    "`delegate_to` must be known before the run",
                )
                .hint("it cannot depend on task results"),
            ]);
        }
        Some(Value::Str(target)) => target,
        _ => {
            return Err(vec![Error::new(
                node.origin.clone(),
                "`delegate_to` must be a host name",
            )]);
        }
    };
    let templated = matches!(&node.value, Value::Str(raw) if ember_template::has_template(raw));
    if templated {
        let errors = delegation(step, &target, node);
        if !errors.is_empty() {
            return Err(errors);
        }
    }
    if local(&target) {
        return Ok(Delegate::Local);
    }
    if inventory.host(&target).is_some() {
        return Ok(Delegate::Host(target));
    }
    let known: Vec<&str> = inventory.hosts().collect();
    let error = Error::new(
        node.origin.clone(),
        format!("`{target}` in `delegate_to` is not a host in the inventory"),
    );
    Err(vec![match ember_model::closest(&target, &known) {
        Some(near) => error.hint(format!("did you mean `{near}`?")),
        None => error,
    }])
}

fn local(target: &str) -> bool {
    target == "localhost" || target == "127.0.0.1"
}

fn delegation(step: &Step, target: &str, node: &Node) -> Vec<Error> {
    let mut errors = Vec::new();
    if [ember_modules::reboot::NAME, META].contains(&step.module.as_str())
        || step.external.is_some()
    {
        errors.push(Error::new(
            node.origin.clone(),
            format!("`{}` cannot be delegated yet", step.module),
        ));
    } else if local(target) {
        if step.run_as.is_some() {
            errors.push(
                Error::new(
                    node.origin.clone(),
                    "a task delegated to localhost runs as you, without `become`",
                )
                .hint("set `become: false` on the task"),
            );
        }
        if CONTROLLER.contains(&step.module.as_str())
            || crate::transfer::handles(&step.module)
            || step.module == ember_modules::unpack::NAME
        {
            errors.push(Error::new(
                node.origin.clone(),
                format!("`{}` cannot be delegated to localhost yet", step.module),
            ));
        }
    }
    errors
}

pub fn pattern_problem(what: &str, near: Option<&str>) -> String {
    let message = format!("{what} matches no host or group");
    match near {
        Some(near) => format!("{message}\n  hint: did you mean `{near}`?"),
        None => message,
    }
}

pub fn step_vars(vars: &Map, step: &Step) -> Result<Option<Map>, Error> {
    if step.defaults.is_empty() && step.vars.is_empty() {
        return Ok(None);
    }
    let base = Node {
        value: Value::Map(vars.clone()),
        tag: None,
        origin: step.origin.clone(),
    };
    let layers = step.defaults.iter().cloned();
    let layers = layers.chain(std::iter::once(base));
    ember_vars::merge(layers.chain(step.vars.iter().cloned())).map(Some)
}

fn check_step(
    templar: &Templar<'_>,
    step: &Step,
    deferred: &std::cell::Cell<bool>,
    report: &mut impl FnMut(Error),
) {
    let Some(items) = &step.items else {
        check_item(templar, step, deferred, report);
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
        check_item(templar, step, deferred, report);
    } else {
        match rendered.map(|node| (node.value, node.tag)) {
            Some((Value::List(list), tag)) => {
                let secret = tag.is_some();
                for (index, item) in list.iter().enumerate() {
                    templar.bind(&step.loop_var, item, secret);
                    if let Some(name) = &step.index_var {
                        templar.bind(name, &int(index, &item.origin), false);
                    }
                    check_item(templar, step, deferred, report);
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

fn validate(external: &External, args: &Node, report: &mut impl FnMut(Error)) {
    let Some(code) = &external.code else {
        return;
    };
    match code.runtime.validate(
        &code.checked,
        &external.module.name,
        crate::data::to_data(args),
    ) {
        Err(message) => report(Error::new(args.origin.clone(), message)),
        Ok(problems) => {
            for problem in problems {
                let origin = field_origin(args, &problem.field);
                let error = Error::new(origin, problem.message);
                report(match problem.hint {
                    Some(hint) => error.hint(hint),
                    None => error,
                });
            }
        }
    }
}

fn field_origin(args: &Node, field: &str) -> Origin {
    let mut node = args;
    for part in field.split('.').filter(|part| !part.is_empty()) {
        let next = match &node.value {
            Value::Map(entries) => entries.get(part),
            Value::List(items) => part
                .parse::<usize>()
                .ok()
                .and_then(|index| items.get(index)),
            _ => None,
        };
        match next {
            Some(found) => node = found,
            None => break,
        }
    }
    node.origin.clone()
}

fn check_item(
    templar: &Templar<'_>,
    step: &Step,
    deferred: &std::cell::Cell<bool>,
    report: &mut impl FnMut(Error),
) {
    let mut unknown_when = step.frames.iter().any(|frame| frame.part == Part::Rescue);
    for condition in &step.when {
        templar.forget_shapes();
        match templar.condition(condition) {
            Ok((false, _)) if !templar.used_shapes() => return,
            Ok(_) => unknown_when |= templar.used_shapes(),
            Err(error) => return report(error),
        }
    }
    for node in step.name.iter().chain(&step.label) {
        if let Err(error) = templar.render(node) {
            report(error);
        }
    }
    if sets_facts(&step.module) {
        bind_facts(templar, step, report);
        return;
    }
    if ACTIONS.contains(&step.module.as_str()) {
        check_action(templar, step, unknown_when, report);
        return;
    }
    templar.forget_shapes();
    match templar.render(&step.args) {
        Ok(rendered) => {
            if templar.used_shapes() {
                if crate::transfer::handles(&step.module) {
                    deferred.set(true);
                } else if ember_modules::command::RUNNERS.contains(&step.module.as_str())
                    && let Some(args) = &rendered
                    && let Err(error) = ember_modules::command::exposed(&step.module, args)
                {
                    report(error);
                }
            } else {
                let args = rendered.unwrap_or_else(|| empty(&step.args.origin));
                if crate::transfer::handles(&step.module) {
                    if let Err(error) = crate::transfer::prepare(templar, step, &args, false) {
                        report(error);
                    }
                } else if let Some(external) = &step.external {
                    match external.module.check(&step.module, &args) {
                        Err(error) => report(error),
                        Ok(checked) => validate(external, &checked, report),
                    }
                } else if ember_modules::AVAILABLE.contains(&step.module.as_str()) {
                    if let Err(error) = ember_modules::prepare(&step.module, &args) {
                        report(error);
                    } else if step.module == ember_modules::unpack::NAME
                        && let Err(error) = crate::transfer::locate_archive(step, &args)
                    {
                        report(error);
                    }
                }
            }
        }
        Err(error) => report(error),
    }
    if step.changed_when.is_empty() && step.failed_when.is_empty() && step.until.is_empty() {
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
    templar.bind_shape(register, step.item_shape());
    for condition in step
        .changed_when
        .iter()
        .chain(&step.failed_when)
        .chain(&step.until)
    {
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

const META: &str = "meta";
pub const SET_FACT: &str = "set_fact";
pub const INCLUDE_VARS: &str = "include_vars";

pub fn sets_facts(module: &str) -> bool {
    module == SET_FACT || module == INCLUDE_VARS
}
pub const ASSERT: &str = "assert";
pub const DEBUG: &str = "debug";
pub const FAIL: &str = "fail";
pub const PAUSE: &str = "pause";
pub const ACTIONS: &[&str] = &[ASSERT, DEBUG, FAIL, PAUSE];
pub const CONTROLLER: &[&str] = &[META, SET_FACT, INCLUDE_VARS, ASSERT, DEBUG, FAIL, PAUSE];

fn role_of(origin: &Origin) -> Option<String> {
    let parts: Vec<&str> = Path::new(&*origin.file)
        .components()
        .filter_map(|part| part.as_os_str().to_str())
        .collect();
    parts.windows(3).rev().find_map(|window| match window {
        ["roles", role, "tasks" | "handlers"] => Some((*role).to_owned()),
        _ => None,
    })
}

fn names(node: &Node) -> Result<Vec<(String, Origin)>, Error> {
    let items = match &node.value {
        Value::List(items) => items.iter().collect(),
        _ => vec![node],
    };
    items
        .into_iter()
        .map(|item| match &item.value {
            Value::Str(name) if ember_template::has_template(name) => Err(Error::new(
                item.origin.clone(),
                "handler names cannot be templated",
            )),
            Value::Str(name) if !name.is_empty() => Ok((name.clone(), item.origin.clone())),
            _ => Err(Error::new(
                item.origin.clone(),
                "`notify` takes a handler name or a list of them",
            )),
        })
        .collect()
}

fn handlers(
    root: &Path,
    play: &Play,
    playbook: &str,
    inherited: &Inherited,
    roles: &[(String, Inherited)],
    problems: &mut Problems,
) -> Vec<Step> {
    let mut seen_roles: Vec<&str> = Vec::new();
    let mut lists: Vec<(&[Task], Option<&str>, Inherited)> = Vec::new();
    for role in &play.roles {
        if !seen_roles.contains(&role.name.as_str()) {
            seen_roles.push(&role.name);
            let privilege = match roles.iter().find(|(name, _)| *name == role.name) {
                Some((_, privilege)) => privilege.clone(),
                None => {
                    let mut own = inherited.clone();
                    if let Err(error) = own.enter(&role.scope()) {
                        problems.error(&error, None);
                    }
                    own
                }
            };
            lists.push((&role.handlers, Some(&role.name), privilege));
        }
    }
    lists.push((&play.handlers, None, inherited.clone()));
    let mut out: Vec<Step> = Vec::new();
    for (tasks, role, privilege) in &lists {
        let (tasks, role) = (*tasks, *role);
        for task in tasks {
            let Task::Module(task) = task else {
                if let Task::Block(block) = task {
                    problems.add(
                        format!("{}: blocks are not supported in handlers", block.origin),
                        None,
                    );
                }
                continue;
            };
            let mut step = match step(root, task, privilege) {
                Ok(step) => step,
                Err(errors) => {
                    for error in errors {
                        problems.error(&error, None);
                    }
                    continue;
                }
            };
            if step.flush {
                problems.add(
                    format!("{}: a handler cannot flush handlers", task.origin),
                    None,
                );
                continue;
            }
            step.role = role.map(str::to_owned);
            let Some(name) = task.name.clone() else {
                problems.add(format!("{}: a handler needs a name", task.origin), None);
                continue;
            };
            if name.contains('\n') {
                problems.add(
                    format!("{}: handler names cannot contain line breaks", task.origin),
                    None,
                );
                continue;
            }
            if ember_template::has_template(&name) {
                problems.add(
                    format!("{}: handler names cannot be templated", task.origin),
                    None,
                );
                continue;
            }
            let listen = match task.keywords.get("listen") {
                Some(node) => match names(node) {
                    Ok(found) => found.into_iter().map(|(name, _)| name).collect(),
                    Err(error) => {
                        problems.error(&error, None);
                        continue;
                    }
                },
                None => Vec::new(),
            };
            if out
                .iter()
                .any(|other| other.role == step.role && other.title == name)
            {
                problems.add(
                    format!(
                        "{}: handler `{name}` is defined twice in {}",
                        task.origin,
                        role.map_or_else(
                            || "this play".to_owned(),
                            |role| format!("role `{role}`")
                        )
                    ),
                    None,
                );
                continue;
            }
            let scope = match role {
                Some(role) => format!("role/{role}"),
                None => playbook.to_owned(),
            };
            step.handler = Some(Handler {
                index: out.len(),
                scope,
                name,
                listen,
            });
            out.push(step);
        }
    }
    out
}

fn answers(handler: &Step, role: Option<&str>, name: &str) -> bool {
    handler.role.as_deref() == role
        && handler
            .handler
            .as_ref()
            .is_some_and(|info| info.name == name || info.listen.iter().any(|topic| topic == name))
}

fn resolve(handlers: &[Step], from: Option<&str>, name: &str) -> Vec<usize> {
    let find = |role: Option<&str>, wanted: &str| -> Vec<usize> {
        handlers
            .iter()
            .enumerate()
            .filter(|(_, handler)| answers(handler, role, wanted))
            .map(|(index, _)| index)
            .collect()
    };
    if let Some(role) = from {
        let found = find(Some(role), name);
        if !found.is_empty() {
            return found;
        }
    }
    if let Some((role, rest)) = name.split_once('.') {
        let found = find(Some(role), rest);
        if !found.is_empty() {
            return found;
        }
    }
    find(None, name)
}

fn missing(handlers: &[Step], from: Option<&str>, name: &str, origin: &Origin) -> Error {
    let error = Error::new(origin.clone(), format!("no handler answers to `{name}`"));
    let last = name.rsplit('.').next().unwrap_or(name);
    let mut near: Vec<String> = Vec::new();
    for wanted in [name, last] {
        for handler in handlers {
            let Some(info) = handler.handler.as_ref() else {
                continue;
            };
            if info.name != wanted && !info.listen.iter().any(|topic| topic == wanted) {
                continue;
            }
            let shown = match handler.role.as_deref() {
                Some(role) if Some(role) != from => format!("{role}.{wanted}"),
                _ => wanted.to_owned(),
            };
            if shown != name && !near.contains(&shown) {
                near.push(shown);
            }
        }
        if !near.is_empty() {
            break;
        }
    }
    match near.as_slice() {
        [] => error.hint(
            "handlers are named within their role: `restart` inside the role, `nginx.restart` from elsewhere",
        ),
        found => error.hint(format!("did you mean `{}`?", found.join("` or `"))),
    }
}

fn notifications(steps: &mut [Step], handlers: &mut [Step], problems: &mut Problems) {
    let mut used = vec![false; handlers.len()];
    let keys: Vec<Notice> = handlers
        .iter()
        .filter_map(|handler| handler.handler.as_ref().map(Handler::notice))
        .collect();
    let found: Vec<Vec<usize>> = steps
        .iter()
        .map(|step| links(step, None, handlers, &mut used, problems))
        .collect();
    for (step, found) in steps.iter_mut().zip(found) {
        apply(step, found, &keys);
    }
    let found: Vec<Vec<usize>> = handlers
        .iter()
        .enumerate()
        .map(|(index, handler)| links(handler, Some(index), handlers, &mut used, problems))
        .collect();
    for (handler, found) in handlers.iter_mut().zip(found) {
        apply(handler, found, &keys);
    }
    for (index, handler) in handlers.iter().enumerate() {
        let notified = used.get(index).copied().unwrap_or(true);
        if !notified && handler.role.is_none() {
            problems.add(
                format!(
                    "{}: handler `{}` is never notified",
                    handler.origin, handler.title
                ),
                None,
            );
        }
    }
}

fn links(
    step: &Step,
    me: Option<usize>,
    handlers: &[Step],
    used: &mut [bool],
    problems: &mut Problems,
) -> Vec<usize> {
    let mut out = Vec::new();
    for (name, origin) in &step.notify {
        let found = resolve(handlers, step.role.as_deref(), name);
        if found.is_empty() {
            problems.error(&missing(handlers, step.role.as_deref(), name, origin), None);
            continue;
        }
        for index in found {
            if me.is_some_and(|me| index <= me) {
                problems.add(
                    format!("{origin}: a handler can only notify handlers defined after it"),
                    None,
                );
                continue;
            }
            if let Some(slot) = used.get_mut(index) {
                *slot = true;
            }
            if !out.contains(&index) {
                out.push(index);
            }
        }
    }
    out
}

fn apply(step: &mut Step, found: Vec<usize>, keys: &[Notice]) {
    step.notices = found
        .iter()
        .filter_map(|index| keys.get(*index).cloned())
        .collect();
    step.notifies = found;
}

fn bind_facts(templar: &Templar<'_>, step: &Step, report: &mut impl FnMut(Error)) {
    let Value::Map(entries) = &step.args.value else {
        return;
    };
    for (name, value) in entries {
        templar.forget_shapes();
        match templar.render(value) {
            Ok(Some(rendered)) if !templar.used_shapes() => {
                let secret = step.secret || rendered.tag.is_some();
                templar.bind(name, &rendered, secret);
            }
            Ok(_) => templar.bind_shape(name, Shape::Unknown),
            Err(error) => {
                report(error);
                templar.bind_shape(name, Shape::Unknown);
            }
        }
    }
}

pub fn set_names(step: &Step) -> Vec<String> {
    match (&step.args.value, sets_facts(&step.module)) {
        (Value::Map(entries), true) => entries.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

fn host_table(inventory: &Inventory, path: &Path) -> ember_template::Hosts {
    inventory
        .matching(&[ember_inventory::ALL.to_owned()])
        .into_iter()
        .filter_map(|host| {
            let mut vars = scope::inventory_vars(inventory, host).ok()?;
            vars.extend(builtins::for_host(inventory, host, Some(path)));
            Some((host.to_owned(), std::sync::Arc::new(vars)))
        })
        .collect()
}

pub fn action_arguments(module: &str) -> &'static [&'static str] {
    match module {
        ASSERT => &["that", "fail_msg", "msg", "success_msg"],
        DEBUG => &["msg", "var"],
        PAUSE => &["seconds", "minutes"],
        _ => &["msg"],
    }
}

pub fn action_args(module: &str, args: &Node) -> Result<(), Error> {
    let allowed = action_arguments(module);
    if module == PAUSE
        && let Value::Map(entries) = &args.value
        && let Some(prompt) = entries.get("prompt")
    {
        return Err(
            Error::new(prompt.origin.clone(), "`pause` cannot ask for input yet")
                .hint("pause for a time with `seconds` or `minutes`"),
        );
    }
    let empty = match &args.value {
        Value::Null => true,
        Value::Map(entries) => entries.is_empty(),
        _ => false,
    };
    if module == FAIL && empty {
        return Ok(());
    }
    if module == ASSERT {
        ember_modules::args::refuse(
            ASSERT,
            args,
            &[(
                "quiet",
                "a passing assert shows nothing unless it has `success_msg`",
            )],
        )?;
    }
    let entries = ember_modules::args::fields(module, args, allowed)?;
    match module {
        ASSERT => {
            let that = entries
                .get("that")
                .ok_or_else(|| Error::new(args.origin.clone(), "`assert` needs `that`"))?;
            conditions(that)?;
            if entries.contains_key("fail_msg") && entries.contains_key("msg") {
                return Err(Error::new(
                    args.origin.clone(),
                    "`assert` takes `fail_msg` or `msg`, not both",
                ));
            }
        }
        DEBUG => match (entries.get("msg"), entries.get("var")) {
            (Some(_), Some(var)) => {
                return Err(Error::new(
                    var.origin.clone(),
                    "`debug` takes `msg` or `var`, not both",
                ));
            }
            (None, None) => {
                return Err(Error::new(
                    args.origin.clone(),
                    "`debug` needs `msg` or `var`",
                ));
            }
            (None, Some(var)) => {
                if !matches!(&var.value, Value::Str(text) if !text.is_empty() && !ember_template::has_template(text))
                {
                    return Err(Error::new(
                        var.origin.clone(),
                        "`var` names a variable or an expression without {{ }}",
                    ));
                }
            }
            (Some(_), None) => {}
        },
        PAUSE => match (entries.get("seconds"), entries.get("minutes")) {
            (Some(_), Some(minutes)) => {
                return Err(Error::new(
                    minutes.origin.clone(),
                    "`pause` takes `seconds` or `minutes`, not both",
                ));
            }
            (None, None) => {
                return Err(Error::new(
                    args.origin.clone(),
                    "`pause` needs `seconds` or `minutes`",
                ));
            }
            _ => {}
        },
        _ => {}
    }
    Ok(())
}

pub fn pause_seconds(value: &Node, key: &str) -> Result<u64, String> {
    let number = match &value.value {
        Value::Int(number) => Some(*number),
        Value::Str(text) => text.trim().parse().ok(),
        _ => None,
    };
    let factor = if key == "minutes" { 60 } else { 1 };
    number
        .and_then(|number| u64::try_from(number).ok())
        .and_then(|number| number.checked_mul(factor))
        .filter(|seconds| *seconds <= 24 * 60 * 60)
        .ok_or_else(|| format!("`{key}` must be a whole number of at most one day"))
}

pub fn action_field<'a>(step: &'a Step, key: &str) -> Option<&'a Node> {
    match &step.args.value {
        Value::Map(entries) => entries.get(key),
        _ => None,
    }
}

pub fn expression(node: &Node) -> Node {
    let text = match &node.value {
        Value::Str(text) => text.clone(),
        _ => String::new(),
    };
    Node {
        value: Value::Str(format!("{{{{ {text} }}}}")),
        tag: None,
        origin: node.origin.clone(),
    }
}

fn check_action(
    templar: &Templar<'_>,
    step: &Step,
    unknown_when: bool,
    report: &mut impl FnMut(Error),
) {
    for key in ["msg", "fail_msg", "success_msg"] {
        if let Some(node) = action_field(step, key)
            && let Err(error) = templar.render(node)
        {
            report(error);
        }
    }
    if let Some(var) = action_field(step, "var")
        && let Err(error) = templar.render(&expression(var))
    {
        report(error);
    }
    let message = |templar: &Templar<'_>, key: &str| {
        action_field(step, key).and_then(|node| match templar.render(node) {
            Ok(Some(Node {
                value: Value::Str(text),
                tag: None,
                ..
            })) if !templar.used_shapes() => Some(text),
            _ => None,
        })
    };
    for key in ["seconds", "minutes"] {
        if step.module == PAUSE
            && let Some(node) = action_field(step, key)
        {
            templar.forget_shapes();
            match templar.render(node) {
                Ok(Some(rendered)) if !templar.used_shapes() => {
                    if let Err(message) = pause_seconds(&rendered, key) {
                        report(Error::new(node.origin.clone(), message));
                    }
                }
                Err(error) => report(error),
                _ => {}
            }
        }
    }
    if step.module == FAIL && !unknown_when {
        let text =
            message(templar, "msg").unwrap_or_else(|| "the task fails on purpose".to_owned());
        report(Error::new(
            step.origin.clone(),
            format!("this host would fail here: {text}"),
        ));
        return;
    }
    if step.module != ASSERT {
        return;
    }
    let Some(that) = action_field(step, "that") else {
        return;
    };
    let Ok(list) = conditions(that) else {
        return;
    };
    for condition in &list {
        templar.forget_shapes();
        match templar.condition(condition) {
            Ok((false, _)) if !templar.used_shapes() && !unknown_when => {
                let shown = match &condition.value {
                    Value::Str(text) => format!("`{}` is false", report::one_line(text)),
                    _ => "the condition is false".to_owned(),
                };
                let text = message(templar, "fail_msg")
                    .or_else(|| message(templar, "msg"))
                    .map_or(shown.clone(), |text| format!("{text} ({shown})"));
                report(Error::new(
                    condition.origin.clone(),
                    format!("this assertion would fail: {text}"),
                ));
                return;
            }
            Ok(_) => {}
            Err(error) => {
                report(error);
                return;
            }
        }
    }
}
