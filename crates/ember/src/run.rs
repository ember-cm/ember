use std::io::Write;
use std::time::Instant;

use ember_model::{Map, Node, Origin, Value};
use ember_protocol::{Data, Failure, Notice, Reply, Request};
use ember_template::Templar;

use crate::connection::{Agents, Connection, Destination, Transport};
use crate::plan::{self, HostPlan, Plan, PlayPlan, Step};

const SHOWN_LINES: usize = 20;
const LABEL_WIDTH: usize = 60;

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub check: bool,
    pub diff: bool,
}

#[derive(Debug, Default)]
struct Tally {
    ok: usize,
    changed: usize,
    skipped: usize,
    failed: usize,
    ignored: usize,
    rescued: usize,
}

#[derive(Clone, Debug)]
enum Unwind {
    To {
        frame: usize,
        rescue: bool,
    },
    Reraise {
        frame: usize,
        outer: Vec<plan::Frame>,
    },
}

struct Host {
    name: String,
    connection: Option<Connection>,
    unreachable: Option<String>,
    project: String,
    pending: Vec<Pending>,
    notified: std::collections::BTreeSet<usize>,
    registered: Vec<(String, Node, bool)>,
    gathered: bool,
    transport: Transport,
    elevated: Vec<(String, Connection)>,
    tally: Tally,
    unwind: Option<Unwind>,
    rescuing: Vec<usize>,
    takes_part: bool,
}

impl Host {
    fn fail_at(&mut self, frames: &[plan::Frame]) {
        match plan::catcher(frames) {
            Some((frame, rescue)) => self.unwind = Some(Unwind::To { frame, rescue }),
            None => self.stop(),
        }
    }

    fn stop(&mut self) {
        self.unwind = None;
        self.rescuing.clear();
        self.tally.failed += 1;
        if let Some(connection) = self.connection.take() {
            let _ = connection.close();
        }
    }

    fn joins(&mut self, step: &Step) -> bool {
        let inside = |id: usize| step.frames.iter().any(|frame| frame.id == id);
        self.rescuing.retain(|id| inside(*id));
        if let Some(Unwind::Reraise { frame, outer }) = &self.unwind {
            if !inside(*frame) {
                let outer = outer.clone();
                self.unwind = None;
                self.fail_at(&outer);
                if self.connection.is_none() {
                    return false;
                }
            }
        }
        match self.unwind.clone() {
            Some(Unwind::To { frame, rescue }) => {
                let Some(position) = step.frames.iter().position(|found| found.id == frame) else {
                    return false;
                };
                match step.frames.get(position).map(|found| found.part) {
                    Some(plan::Part::Rescue) if rescue => {
                        self.unwind = None;
                        self.rescuing.push(frame);
                        self.tally.rescued += 1;
                        true
                    }
                    Some(plan::Part::Always) => {
                        self.unwind = Some(Unwind::Reraise {
                            frame,
                            outer: step.frames.get(..position).unwrap_or_default().to_vec(),
                        });
                        true
                    }
                    _ => false,
                }
            }
            Some(Unwind::Reraise { .. }) => true,
            None => step
                .frames
                .iter()
                .all(|frame| frame.part != plan::Part::Rescue || self.rescuing.contains(&frame.id)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Ok,
    Changed,
    Skipped,
    Failed,
}

struct Item {
    status: Status,
    reason: Option<String>,
    result: Node,
    changes: Vec<String>,
    diff: Vec<String>,
    label: Option<String>,
    facts: Vec<(String, Node, bool)>,
}

struct Report {
    name: String,
    lines: Vec<String>,
    lost: Option<String>,
}

pub fn run(plan: &Plan, agents: &Agents, options: Options) -> Result<Vec<String>, String> {
    let started = Instant::now();
    if options.check {
        say("check mode: hosts are read, nothing is changed");
    }
    let mut hosts = connect(plan, agents);
    let width = hosts
        .iter()
        .map(|host| host.name.chars().count())
        .max()
        .unwrap_or(0);
    review(plan, &mut hosts, options, width);
    for play in &plan.plays {
        say(&format!("\nplay {}", play.name));
        for host in &mut hosts {
            host.notified.clear();
            if play.hosts.iter().any(|planned| planned.host == host.name) {
                for info in play
                    .handlers
                    .iter()
                    .filter_map(|handler| handler.handler.as_ref())
                {
                    if host
                        .pending
                        .iter()
                        .any(|entry| entry.notice == info.notice())
                    {
                        host.notified.insert(info.index);
                    }
                }
            }
        }
        gather(play, &mut hosts, width);
        for step in &play.steps {
            if step.flush {
                flush(play, &mut hosts, agents, options, width);
            } else {
                execute(play, step, &mut hosts, agents, options, width);
            }
        }
        for host in &mut hosts {
            if host.unwind.is_some() && host.connection.is_some() {
                host.stop();
            }
            host.rescuing.clear();
        }
        flush(play, &mut hosts, agents, options, width);
    }
    let mut lines = vec![format!(
        "\nsummary after {:.1} s{}",
        started.elapsed().as_secs_f64(),
        if options.check { " (check mode)" } else { "" }
    )];
    let mut troubled = 0;
    for host in hosts {
        let name = format!("{:width$}", host.name);
        let stopped = host.connection.is_none();
        if let Some(connection) = host.connection {
            if let Err(error) = connection.close() {
                lines.push(format!("  {name}  closing failed: {error}"));
                troubled += 1;
                continue;
            }
        }
        if host.unreachable.is_some() {
            lines.push(format!("  {name}  unreachable"));
            troubled += 1;
            continue;
        }
        if stopped {
            troubled += 1;
        }
        let tally = &host.tally;
        let mut ignored = if tally.ignored > 0 {
            format!("  ignored {}", tally.ignored)
        } else {
            String::new()
        };
        if tally.rescued > 0 {
            ignored.push_str(&format!("  rescued {}", tally.rescued));
        }
        lines.push(format!(
            "  {name}  ok {}  changed {}  skipped {}  failed {}{ignored}",
            tally.ok, tally.changed, tally.skipped, tally.failed
        ));
    }
    if troubled == 0 {
        return Ok(lines);
    }
    for line in lines {
        say(&line);
    }
    Err(format!(
        "{troubled} host{} did not finish",
        if troubled == 1 { "" } else { "s" }
    ))
}

fn connect(plan: &Plan, agents: &Agents) -> Vec<Host> {
    let mut destinations: Vec<&Destination> = Vec::new();
    for planned in plan.plays.iter().flat_map(|play| &play.hosts) {
        if !destinations
            .iter()
            .any(|known| known.name == planned.destination.name)
        {
            destinations.push(&planned.destination);
        }
    }
    let started = Instant::now();
    type Opened = (Connection, Vec<Pending>, Vec<(String, Connection)>);
    let opened: Vec<Result<Opened, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = destinations
            .iter()
            .map(|destination| {
                let transport = Transport::to((*destination).clone());
                let name = destination.name.clone();
                let project = plan.project.id.as_str();
                let mut users: Vec<&str> = Vec::new();
                for planned in plan.plays.iter().flat_map(|play| &play.hosts) {
                    if planned.host == name {
                        for user in &planned.users {
                            if !users.contains(&user.as_str()) {
                                users.push(user);
                            }
                        }
                    }
                }
                scope.spawn(move || {
                    let mut connection = Connection::open(&transport, agents)?;
                    let pending = pending(&mut connection, project, &[], &[]).map_err(|error| {
                        format!("{name}: cannot read pending handlers: {error}")
                    })?;
                    let opened: Vec<Result<Connection, String>> = std::thread::scope(|inner| {
                        let handles: Vec<_> = users
                            .iter()
                            .map(|user| {
                                let transport = &transport;
                                inner.spawn(move || {
                                    Connection::open_as(transport, agents, Some(user))
                                })
                            })
                            .collect();
                        handles
                            .into_iter()
                            .map(|handle| {
                                handle
                                    .join()
                                    .unwrap_or_else(|_| Err("the become thread failed".to_owned()))
                            })
                            .collect()
                    });
                    let mut elevated = Vec::new();
                    for (user, opened) in users.iter().zip(opened) {
                        elevated.push(((*user).to_owned(), opened?));
                    }
                    Ok((connection, pending, elevated))
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| Err("the connection thread failed".to_owned()))
            })
            .collect()
    });
    let mut hosts = Vec::new();
    for (destination, result) in destinations.into_iter().zip(opened) {
        let (connection, pending, elevated, unreachable) = match result {
            Ok((connection, pending, elevated)) => (Some(connection), pending, elevated, None),
            Err(error) => {
                say(&format!("unreachable: {error}"));
                (None, Vec::new(), Vec::new(), Some(error))
            }
        };
        hosts.push(Host {
            name: destination.name.clone(),
            connection,
            unreachable,
            registered: Vec::new(),
            gathered: false,
            transport: Transport::to(destination.clone()),
            elevated,
            project: plan.project.id.clone(),
            pending,
            notified: std::collections::BTreeSet::new(),
            tally: Tally::default(),
            unwind: None,
            rescuing: Vec::new(),
            takes_part: true,
        });
    }
    let reached = hosts
        .iter()
        .filter(|host| host.connection.is_some())
        .count();
    say(&format!(
        "connected to {reached} of {} hosts in {} ms",
        hosts.len(),
        started.elapsed().as_millis()
    ));
    hosts
}

fn gather(play: &PlayPlan, hosts: &mut [Host], width: usize) {
    let started = Instant::now();
    let mut wanted: Vec<&mut Host> = hosts
        .iter_mut()
        .filter(|host| host.connection.is_some() && !host.gathered)
        .filter(|host| {
            play.hosts
                .iter()
                .any(|planned| planned.host == host.name && planned.facts)
        })
        .collect();
    if wanted.is_empty() {
        return;
    }
    let results: Vec<Result<Node, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = wanted
            .iter_mut()
            .map(|host| {
                let connection = host.connection.as_mut();
                scope.spawn(move || match connection {
                    Some(connection) => facts(connection),
                    None => Err("not connected".to_owned()),
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| Err("the facts thread failed".to_owned()))
            })
            .collect()
    });
    let count = wanted.len();
    let mut lines = Vec::new();
    for (host, result) in wanted.into_iter().zip(results) {
        match result {
            Ok(facts) => {
                host.gathered = true;
                host.registered.push(("facts".to_owned(), facts, false));
            }
            Err(message) => {
                lines.push(format!("  {:width$}  unreachable: {message}", host.name));
                host.unreachable = Some(message);
                host.connection = None;
            }
        }
    }
    say(&format!(
        "facts from {count} host{} in {} ms",
        if count == 1 { "" } else { "s" },
        started.elapsed().as_millis()
    ));
    for line in lines {
        say(&line);
    }
}

fn facts(connection: &mut Connection) -> Result<Node, String> {
    let reply = connection
        .call(&Request::Facts)?
        .map_err(|failure| failure.message)?;
    let data = reply.data.unpack().map_err(|error| error.to_string())?;
    let origin = Origin {
        file: std::sync::Arc::from("facts"),
        line: 0,
        column: 0,
    };
    Ok(to_node(&data, &origin))
}

fn flush(play: &PlayPlan, hosts: &mut [Host], agents: &Agents, options: Options, width: usize) {
    for handler in &play.handlers {
        execute(play, handler, hosts, agents, options, width);
    }
}

fn execute(
    play: &PlayPlan,
    step: &Step,
    hosts: &mut [Host],
    agents: &Agents,
    options: Options,
    width: usize,
) {
    let index = step.handler.as_ref().map(|info| info.index);
    for host in hosts.iter_mut() {
        host.takes_part = index.is_some()
            || (host.connection.is_some()
                && play.hosts.iter().any(|planned| planned.host == host.name)
                && host.joins(step));
    }
    let mut active: Vec<(&mut Host, &HostPlan)> = hosts
        .iter_mut()
        .filter(|host| host.connection.is_some() && host.takes_part)
        .filter(|host| index.is_none_or(|index| host.notified.contains(&index)))
        .filter_map(|host| {
            let planned = play
                .hosts
                .iter()
                .find(|planned| planned.host == host.name)?;
            Some((host, planned))
        })
        .collect();
    if active.is_empty() {
        return;
    }
    let reports: Vec<Report> = std::thread::scope(|scope| {
        let handles: Vec<_> = active
            .iter_mut()
            .map(|(host, planned)| {
                let host: &mut Host = host;
                let vars = &planned.vars;
                let hostvars = &play.hostvars;
                scope.spawn(move || perform(host, vars, hostvars, agents, step, options, width))
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle.join().unwrap_or_else(|_| Report {
                    name: step.title.clone(),
                    lines: Vec::new(),
                    lost: Some("the task thread failed".to_owned()),
                })
            })
            .collect()
    });
    let first = reports.first().map(|report| report.name.as_str());
    let same = reports
        .iter()
        .all(|report| Some(report.name.as_str()) == first);
    let shown = match &step.handler {
        Some(info) => match &step.role {
            Some(role) => format!("handler {role}.{}", info.name),
            None => format!("handler {}", info.name),
        },
        None => format!("task {}", first.filter(|_| same).unwrap_or(&step.title)),
    };
    say(&format!("{shown}  ({})", step.origin));
    for ((host, _), report) in active.iter_mut().zip(reports) {
        for line in &report.lines {
            say(line);
        }
        if let Some(message) = report.lost {
            say(&format!("  {:width$}  unreachable: {message}", host.name));
            host.unreachable = Some(message);
            host.connection = None;
        }
    }
}

#[derive(Debug)]
struct Pending {
    notice: Notice,
    notified: i64,
}

fn pending(
    connection: &mut Connection,
    project: &str,
    add: &[Notice],
    clear: &[Notice],
) -> Result<Vec<Pending>, String> {
    let request = Request::Pending {
        project: project.to_owned(),
        add: add.to_vec(),
        clear: clear.to_vec(),
    };
    let reply = connection
        .call(&request)?
        .map_err(|failure| failure.message)?;
    let unexpected = || "the agent sent an unexpected list of pending handlers".to_owned();
    let Data::List(items) = reply.data.unpack().map_err(|error| error.to_string())? else {
        return Err(unexpected());
    };
    items
        .iter()
        .map(|item| {
            match (
                data_field(item, "scope"),
                data_field(item, "name"),
                data_field(item, "notified"),
            ) {
                (Some(Data::Str(scope)), Some(Data::Str(name)), Some(Data::Int(notified))) => {
                    Ok(Pending {
                        notice: Notice {
                            scope: scope.clone(),
                            name: name.clone(),
                        },
                        notified: *notified,
                    })
                }
                _ => Err(unexpected()),
            }
        })
        .collect()
}

fn review(plan: &Plan, hosts: &mut [Host], options: Options, width: usize) {
    let mut lines = Vec::new();
    for host in hosts.iter_mut() {
        let plays: Vec<&PlayPlan> = plan
            .plays
            .iter()
            .filter(|play| play.hosts.iter().any(|planned| planned.host == host.name))
            .collect();
        let mut forget = Vec::new();
        for entry in &host.pending {
            let runs = plays.iter().any(|play| {
                play.handlers
                    .iter()
                    .filter_map(|handler| handler.handler.as_ref())
                    .any(|info| info.notice() == entry.notice)
            });
            let covered = plays
                .iter()
                .any(|play| play.scopes.contains(&entry.notice.scope));
            let what = if runs {
                String::new()
            } else if covered {
                forget.push(entry.notice.clone());
                if options.check {
                    ", which no longer exists; it would be forgotten".to_owned()
                } else {
                    ", which no longer exists; forgotten".to_owned()
                }
            } else {
                ", which this run does not include; it stays pending".to_owned()
            };
            lines.push(format!(
                "  {:width$}  since {}: handler {}{what}",
                host.name,
                utc(entry.notified),
                shown(&entry.notice)
            ));
        }
        if forget.is_empty() || options.check {
            continue;
        }
        host.pending.retain(|entry| !forget.contains(&entry.notice));
        let project = host.project.clone();
        if let Some(connection) = host.connection.as_mut() {
            if let Err(message) = pending(connection, &project, &[], &forget) {
                lines.push(format!(
                    "  {:width$}  could not forget the pending handlers: {message}",
                    host.name
                ));
            }
        }
    }
    if !lines.is_empty() {
        say("\nhandlers notified by earlier runs that did not finish");
        for line in lines {
            say(&line);
        }
    }
}

fn shown(notice: &Notice) -> String {
    match notice.scope.split_once('/') {
        Some(("role", role)) => format!("{role}.{}", notice.name),
        Some((_, file)) => format!("{} ({file})", notice.name),
        None => notice.name.clone(),
    }
}

fn utc(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let era = (days + 719_468).div_euclid(146_097);
    let day_of_era = days + 719_468 - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        rest / 3600,
        rest % 3600 / 60
    )
}

fn perform(
    host: &mut Host,
    vars: &Map,
    hostvars: &std::sync::Arc<ember_template::Hosts>,
    agents: &Agents,
    step: &Step,
    options: Options,
    width: usize,
) -> Report {
    let shown = format!("{:width$}", host.name);
    let run_check = options.check;
    let options = Options {
        check: step.check_mode.unwrap_or(options.check),
        ..options
    };
    if host.connection.is_none() {
        return Report {
            name: step.title.clone(),
            lines: Vec::new(),
            lost: Some("not connected".to_owned()),
        };
    };
    let templar = Templar::new(vars).with_hosts(std::sync::Arc::clone(hostvars));
    for (name, node, secret) in &host.registered {
        templar.bind(name, node, *secret);
    }
    templar.bind("check_mode", &boolean(run_check, &step.origin), false);
    let name = step
        .name
        .as_ref()
        .and_then(|node| templar.render(node).ok().flatten())
        .and_then(|node| match node.value {
            Value::Str(text) => Some(text),
            _ => None,
        })
        .unwrap_or_else(|| step.title.clone());
    let mut items = Vec::new();
    let mut lost = None;
    let user = match &step.run_as {
        None => Ok(None),
        Some(node) => match templar.render(node) {
            Ok(Some(Node {
                value: Value::Str(user),
                ..
            })) => Ok(Some(user)),
            Ok(_) => Err("`become_user` must be a user name".to_owned()),
            Err(error) => Err(error.to_string()),
        },
    };
    match user.and_then(|user| connection_for(host, user.as_deref(), agents)) {
        Err(message) => items.push(Item::failed(message, &step.origin)),
        Ok(connection) => {
            let mut session = ember_modules::Session::default();
            let mut target = if step.delegate {
                Target::Local(&mut session)
            } else {
                Target::Remote(connection)
            };
            let connection = &mut target;
            match &step.items {
                None => match run_item(&templar, step, connection, options) {
                    Ok(item) => items.push(item),
                    Err(message) => lost = Some(message),
                },
                Some(list) => match templar.render(list) {
                    Err(error) => items.push(Item::failed(error.to_string(), &step.origin)),
                    Ok(None) => {}
                    Ok(Some(Node {
                        value: Value::List(values),
                        tag,
                        ..
                    })) => {
                        let secret = step.secret || tag.is_some();
                        for (index, value) in values.iter().enumerate() {
                            templar.bind(&step.loop_var, value, secret);
                            if let Some(index_var) = &step.index_var {
                                templar.bind(index_var, &plan::int(index, &step.origin), false);
                            }
                            match run_item(&templar, step, connection, options) {
                                Ok(mut item) => {
                                    item.label = Some(label(&templar, step, value, secret));
                                    insert(&mut item.result, &step.loop_var, value.clone());
                                    items.push(item);
                                }
                                Err(message) => {
                                    lost = Some(message);
                                    break;
                                }
                            }
                        }
                    }
                    Ok(Some(other)) => items.push(Item::failed(
                        format!("`loop` must be a list, not {}", kind(&other.value)),
                        &step.origin,
                    )),
                },
            }
        }
    }
    if lost.is_some() {
        return Report {
            name,
            lines: Vec::new(),
            lost,
        };
    }
    let status = if items.iter().any(|item| item.status == Status::Failed) {
        Status::Failed
    } else if items.iter().any(|item| item.status == Status::Changed) {
        Status::Changed
    } else if items.iter().all(|item| item.status == Status::Skipped) {
        Status::Skipped
    } else {
        Status::Ok
    };
    for item in &items {
        for (name, value, secret) in &item.facts {
            host.registered.retain(|(known, _, _)| known != name);
            host.registered.push((name.clone(), value.clone(), *secret));
        }
    }
    if let Some(register) = &step.register {
        let value = if step.items.is_some() {
            let results: Vec<Node> = items.iter().map(|item| item.result.clone()).collect();
            let mut entries = Map::new();
            entries.insert(
                "changed".to_owned(),
                boolean(status == Status::Changed, &step.origin),
            );
            entries.insert(
                "failed".to_owned(),
                boolean(status == Status::Failed, &step.origin),
            );
            entries.insert(
                "skipped".to_owned(),
                boolean(status == Status::Skipped, &step.origin),
            );
            entries.insert(
                "results".to_owned(),
                node(Value::List(results), &step.origin),
            );
            node(Value::Map(entries), &step.origin)
        } else {
            items
                .first()
                .map_or_else(|| plan::empty(&step.origin), |item| item.result.clone())
        };
        host.registered.retain(|(known, _, _)| known != register);
        host.registered.push((register.clone(), value, step.secret));
    }
    let mut lines = Vec::new();
    if items.is_empty() {
        lines.push(format!("  {shown}  skipped: the loop has no items"));
    }
    for item in &items {
        let label = item
            .label
            .as_ref()
            .map(|label| format!("  ({label})"))
            .unwrap_or_default();
        let text = match (item.status, &item.reason) {
            (Status::Ok, Some(message)) => format!("ok: {}", message.replace('\n', "\n      ")),
            (Status::Ok, None) => format!("ok{}", retried(&item.result)),
            (Status::Changed, _) => format!("changed{}", retried(&item.result)),
            (Status::Skipped, reason) => {
                format!("skipped: {}", reason.as_deref().unwrap_or("nothing to do"))
            }
            (Status::Failed, reason) => {
                let ignored = if step.ignore_errors { " (ignored)" } else { "" };
                match field(&item.result, "rc") {
                    Some(Value::Int(rc)) if *rc != 0 || reason.is_none() => {
                        match field(&item.result, "msg") {
                            Some(Value::Str(message)) if !step.secret => {
                                format!("failed{ignored} with exit code {rc}: {message}")
                            }
                            _ => format!("failed{ignored} with exit code {rc}"),
                        }
                    }
                    _ if step.secret => {
                        format!("failed{ignored}: the reason is hidden because the task is secret")
                    }
                    _ => format!(
                        "failed{ignored}: {}",
                        reason.as_deref().unwrap_or("no reason given")
                    ),
                }
            }
        };
        lines.push(format!("  {shown}  {text}{label}"));
        if item.status == Status::Failed {
            lines.extend(details(&item.result, step.secret));
        } else if options.diff && !step.secret {
            lines.extend(item.changes.iter().map(|change| format!("    ~ {change}")));
            lines.extend(item.diff.iter().cloned());
        }
    }
    let project = host.project.clone();
    if status == Status::Changed && !step.notifies.is_empty() {
        host.notified.extend(step.notifies.iter().copied());
        if !options.check {
            if let Some(connection) = host.connection.as_mut() {
                if let Err(message) = pending(connection, &project, &step.notices, &[]) {
                    lines.push(format!(
                        "  {shown}  could not remember the notified handlers: {message}"
                    ));
                }
            }
        }
    }
    if let (Some(info), false) = (&step.handler, status == Status::Failed) {
        host.notified.remove(&info.index);
        if !options.check {
            host.pending.retain(|entry| entry.notice != info.notice());
            if let Some(connection) = host.connection.as_mut() {
                if let Err(message) = pending(connection, &project, &[], &[info.notice()]) {
                    lines.push(format!(
                        "  {shown}  could not clear the pending handler: {message}"
                    ));
                }
            }
        }
    }
    let tally = &mut host.tally;
    match status {
        Status::Ok => tally.ok += 1,
        Status::Changed => tally.changed += 1,
        Status::Skipped => tally.skipped += 1,
        Status::Failed if step.ignore_errors => tally.ignored += 1,
        Status::Failed => host.fail_at(&step.frames),
    }
    Report {
        name,
        lines,
        lost: None,
    }
}

enum Target<'a> {
    Remote(&'a mut Connection),
    Local(&'a mut ember_modules::Session),
}

impl Target<'_> {
    fn call(&mut self, request: &Request) -> Result<Result<Reply, Failure>, String> {
        match self {
            Self::Remote(connection) => connection.call(request),
            Self::Local(session) => match request {
                Request::Module { name, args, check } => Ok(session
                    .run(name, args, *check)
                    .map(Reply::from)
                    .map_err(|message| Failure { message })),
                _ => Err("only modules run on localhost".to_owned()),
            },
        }
    }

    fn upload_file(&mut self, hash: &str, path: &std::path::Path) -> Result<(), String> {
        match self {
            Self::Remote(connection) => connection.upload_file(hash, path),
            Self::Local(_) => Err("files are not uploaded to localhost".to_owned()),
        }
    }
}

fn run_item(
    templar: &Templar<'_>,
    step: &Step,
    connection: &mut Target<'_>,
    options: Options,
) -> Result<Item, String> {
    let mut item = attempt(templar, step, connection, options)?;
    if step.until.is_empty() || item.status == Status::Skipped {
        return Ok(item);
    }
    let Some(register) = &step.register else {
        return Ok(item);
    };
    let mut attempts = 1;
    loop {
        templar.bind(register, &item.result, step.secret);
        let mut unmet = None;
        for condition in &step.until {
            match templar.condition(condition) {
                Ok((true, _)) => {}
                Ok((false, _)) => {
                    unmet = Some(match &condition.value {
                        Value::Str(expression) => format!("`{expression}` is still false"),
                        _ => "the condition is still false".to_owned(),
                    });
                    break;
                }
                Err(error) => {
                    unmet = Some(error.to_string());
                    break;
                }
            }
        }
        templar.unbind(register);
        insert(
            &mut item.result,
            "attempts",
            plan::int(attempts, &step.origin),
        );
        let Some(unmet) = unmet else {
            return Ok(item);
        };
        if options.check {
            let reason = match step.retries {
                0 => format!("{unmet}; the run would not retry"),
                1 => format!("{unmet}; the run would retry once"),
                retries => format!("{unmet}; the run would retry up to {retries} times"),
            };
            insert(&mut item.result, "skipped", boolean(true, &step.origin));
            insert(&mut item.result, "skip_reason", text(&reason, &step.origin));
            item.status = Status::Skipped;
            item.reason = Some(reason);
            return Ok(item);
        }
        if attempts > step.retries as usize {
            let reason = format!(
                "{unmet} after {attempts} {}",
                if attempts == 1 { "attempt" } else { "attempts" }
            );
            insert(&mut item.result, "failed", boolean(true, &step.origin));
            insert(&mut item.result, "msg", text(&reason, &step.origin));
            item.status = Status::Failed;
            item.reason = Some(reason);
            return Ok(item);
        }
        std::thread::sleep(std::time::Duration::from_secs(step.delay));
        attempts += 1;
        item = attempt(templar, step, connection, options)?;
    }
}

fn attempt(
    templar: &Templar<'_>,
    step: &Step,
    connection: &mut Target<'_>,
    options: Options,
) -> Result<Item, String> {
    for condition in &step.when {
        match templar.condition(condition) {
            Ok((true, _)) => {}
            Ok((false, _)) => {
                let reason = match &condition.value {
                    Value::Str(expression) => format!("`{expression}` is false"),
                    _ => "the condition is false".to_owned(),
                };
                return Ok(Item::skipped(reason, &step.origin));
            }
            Err(error) => return Ok(Item::failed(error.to_string(), &step.origin)),
        }
    }
    if step.module == plan::SET_FACT {
        return Ok(set_facts(templar, step));
    }
    if [plan::ASSERT, plan::DEBUG, plan::FAIL].contains(&step.module.as_str()) {
        return Ok(action(templar, step));
    }
    let args = match templar.render(&step.args) {
        Ok(rendered) => rendered.unwrap_or_else(|| plan::empty(&step.args.origin)),
        Err(error) => return Ok(Item::failed(error.to_string(), &step.origin)),
    };
    let transfer = if crate::transfer::handles(&step.module) {
        match crate::transfer::prepare(templar, step, &args, options.diff) {
            Ok(prepared) => Some(prepared),
            Err(error) => return Ok(Item::failed(error.to_string(), &step.origin)),
        }
    } else {
        None
    };
    let archive = if step.module == ember_modules::unpack::NAME {
        match crate::transfer::archive(step, &args) {
            Ok(archive) => archive,
            Err(message) => return Ok(Item::failed(message, &step.origin)),
        }
    } else {
        None
    };
    let (name, bytes) = match (&transfer, &archive) {
        (Some(prepared), _) => (
            ember_modules::copy::NAME,
            ember_protocol::to_body(&prepared.args).map_err(|error| error.to_string()),
        ),
        (None, Some(archive)) => (step.module.as_str(), Ok(archive.args.clone())),
        (None, None) => match &step.environment {
            Some(environment) => (
                step.module.as_str(),
                environment_of(templar, environment).and_then(|pairs| {
                    ember_modules::command::with_environment(&args, pairs)
                        .map_err(|error| error.to_string())
                }),
            ),
            None => (
                step.module.as_str(),
                ember_modules::prepare(&step.module, &args).map_err(|error| error.to_string()),
            ),
        },
    };
    let bytes = match bytes {
        Ok(bytes) => bytes,
        Err(message) => return Ok(Item::failed(message, &step.origin)),
    };
    let mut request = Request::Module {
        name: name.to_owned(),
        args: bytes,
        check: options.check,
    };
    let mut uploaded = false;
    let (reply, mut data) = loop {
        let reply = match connection.call(&request)? {
            Ok(reply) => reply,
            Err(failure) => return Ok(Item::failed(failure.message, &step.origin)),
        };
        let data = reply
            .data
            .clone()
            .unpack()
            .map_err(|error| format!("the agent sent broken data: {error}"))?;
        if matches!(data_field(&data, "need_upload"), Some(Data::Bool(true))) {
            match &archive {
                Some(archive) if !uploaded => {
                    if let Err(message) = connection.upload_file(&archive.sha256, &archive.path) {
                        return Ok(Item::failed(message, &step.origin));
                    }
                    uploaded = true;
                    continue;
                }
                _ => return Err("the agent asked for the archive twice".to_owned()),
            }
        }
        let wants = matches!(data_field(&data, "need_content"), Some(Data::Bool(true)));
        match (&transfer, wants) {
            (Some(prepared), true) if prepared.args.content.is_none() => {
                let mut full = prepared.args.clone();
                full.content = Some(prepared.content.clone());
                request = Request::Module {
                    name: name.to_owned(),
                    args: ember_protocol::to_body(&full).map_err(|error| error.to_string())?,
                    check: options.check,
                };
            }
            (_, true) => return Err("the agent asked for content twice".to_owned()),
            (_, false) => break (reply, data),
        }
    };
    let mut diff = Vec::new();
    if let (Some(prepared), true) = (&transfer, options.diff && reply.changed) {
        if prepared.secret || step.secret {
            diff.push("    content hidden because it contains secrets".to_owned());
        } else {
            let before = match (data_field(&data, "before"), data_field(&data, "created")) {
                (Some(Data::Str(before)), _) => Some(before.clone()),
                (_, Some(Data::Bool(true))) => Some(String::new()),
                _ => None,
            };
            if let Some(before) = before {
                diff = crate::transfer::diff(&before, &prepared.content, &prepared.args.dest);
            }
        }
    }
    if let Data::Map(entries) = &mut data {
        entries.retain(|(key, _)| key != "before" && key != "created");
    }
    let mut result = to_node(&ember_modules::registered(&step.module, data), &step.origin);
    let skipped = reply.skipped.clone();
    insert(&mut result, "changed", boolean(reply.changed, &step.origin));
    insert(&mut result, "failed", boolean(reply.failed, &step.origin));
    insert(
        &mut result,
        "skipped",
        boolean(skipped.is_some(), &step.origin),
    );
    if let Some(reason) = &skipped {
        insert(&mut result, "skip_reason", text(reason, &step.origin));
        return Ok(Item {
            status: Status::Skipped,
            reason: skipped,
            result,
            changes: Vec::new(),
            diff: Vec::new(),
            label: None,
            facts: Vec::new(),
        });
    }
    let mut changed = reply.changed;
    let mut failed = reply.failed;
    let mut reason = None;
    if !step.changed_when.is_empty() || !step.failed_when.is_empty() {
        if let Some(register) = &step.register {
            templar.bind(register, &result, step.secret);
        }
        match all(templar, &step.changed_when) {
            Ok(Some(value)) => changed = value,
            Ok(None) => {}
            Err(message) => {
                failed = true;
                reason = Some(message);
            }
        }
        match all(templar, &step.failed_when) {
            Ok(Some(value)) => failed = value || reason.is_some(),
            Ok(None) => {}
            Err(message) => {
                failed = true;
                reason = Some(message);
            }
        }
        if let Some(register) = &step.register {
            templar.unbind(register);
        }
        insert(&mut result, "changed", boolean(changed, &step.origin));
        insert(&mut result, "failed", boolean(failed, &step.origin));
    }
    let status = match (failed, changed) {
        (true, _) => Status::Failed,
        (false, true) => Status::Changed,
        (false, false) => Status::Ok,
    };
    if let Some(message) = &reason {
        insert(&mut result, "msg", text(message, &step.origin));
    }
    Ok(Item {
        status,
        reason,
        result,
        changes: if ember_modules::args::secret(&args) && !reply.changes.is_empty() {
            vec!["details hidden because the arguments contain secrets".to_owned()]
        } else {
            reply.changes
        },
        diff,
        label: None,
        facts: Vec::new(),
    })
}

fn environment_of(
    templar: &Templar<'_>,
    environment: &Node,
) -> Result<Vec<(String, String)>, String> {
    let rendered = templar
        .render(environment)
        .map_err(|error| error.to_string())?
        .map(|node| node.value);
    let Some(Value::Map(entries)) = rendered else {
        return Err("`environment` must be a map".to_owned());
    };
    entries
        .into_iter()
        .map(|(name, value)| match value.value {
            Value::Str(text) => Ok((name, text)),
            Value::Int(number) => Ok((name, number.to_string())),
            Value::Float(number) => Ok((name, number.to_string())),
            Value::Bool(flag) => Ok((name, flag.to_string())),
            _ => Err(format!(
                "the value of `{name}` in `environment` must be text"
            )),
        })
        .collect()
}

fn action(templar: &Templar<'_>, step: &Step) -> Item {
    let text = |key: &str| -> Result<Option<(String, bool)>, String> {
        let Some(node) = plan::action_field(step, key) else {
            return Ok(None);
        };
        match templar.render(node) {
            Ok(Some(rendered)) => {
                let secret = rendered.tag.is_some();
                let shown = match rendered.value {
                    Value::Str(text) => text,
                    other => compact(&other),
                };
                Ok(Some((shown, secret)))
            }
            Ok(None) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    };
    let hidden = |found: Option<(String, bool)>| {
        found.map(|(text, secret)| {
            if secret || step.secret {
                "the message is hidden because it contains secrets".to_owned()
            } else {
                text
            }
        })
    };
    match step.module.as_str() {
        plan::FAIL => match text("msg") {
            Ok(found) => Item::failed(
                hidden(found).unwrap_or_else(|| "the task fails on purpose".to_owned()),
                &step.origin,
            ),
            Err(message) => Item::failed(message, &step.origin),
        },
        plan::DEBUG => {
            let rendered = match plan::action_field(step, "var") {
                Some(var) => templar.render(&plan::expression(var)),
                None => {
                    plan::action_field(step, "msg").map_or(Ok(None), |node| templar.render(node))
                }
            };
            match rendered {
                Ok(value) => {
                    let value = value.unwrap_or_else(|| node(Value::Null, &step.origin));
                    let secret = step.secret || value.tag.is_some();
                    let shown = if secret {
                        "hidden".to_owned()
                    } else {
                        match &value.value {
                            Value::Str(text) => text.clone(),
                            other => compact(other),
                        }
                    };
                    let mut item = ok_item(step);
                    insert(&mut item.result, "msg", value);
                    item.reason = Some(shown);
                    item
                }
                Err(error) => Item::failed(error.to_string(), &step.origin),
            }
        }
        _ => {
            let list = plan::action_field(step, "that")
                .map(|that| match &that.value {
                    Value::List(items) => items.clone(),
                    _ => vec![that.clone()],
                })
                .unwrap_or_default();
            for condition in &list {
                match templar.condition(condition) {
                    Ok((true, _)) => {}
                    Ok((false, _)) => {
                        let shown = match &condition.value {
                            Value::Str(text) => format!("`{text}` is false"),
                            _ => "the condition is false".to_owned(),
                        };
                        let message = text("fail_msg")
                            .and_then(|found| match found {
                                Some(found) => Ok(Some(found)),
                                None => text("msg"),
                            })
                            .map(hidden);
                        let message = match message {
                            Ok(Some(message)) => format!("{message} ({shown})"),
                            Ok(None) => format!("assertion failed: {shown}"),
                            Err(error) => error,
                        };
                        return Item::failed(message, &step.origin);
                    }
                    Err(error) => return Item::failed(error.to_string(), &step.origin),
                }
            }
            ok_item(step)
        }
    }
}

fn ok_item(step: &Step) -> Item {
    let mut result = plan::empty(&step.origin);
    insert(&mut result, "changed", boolean(false, &step.origin));
    insert(&mut result, "failed", boolean(false, &step.origin));
    insert(&mut result, "skipped", boolean(false, &step.origin));
    Item {
        status: Status::Ok,
        reason: None,
        result,
        changes: Vec::new(),
        diff: Vec::new(),
        label: None,
        facts: Vec::new(),
    }
}

fn set_facts(templar: &Templar<'_>, step: &Step) -> Item {
    let Value::Map(entries) = &step.args.value else {
        return Item::failed("`set_fact` takes a map".to_owned(), &step.origin);
    };
    let mut facts = Vec::new();
    for (name, value) in entries {
        match templar.render(value) {
            Ok(Some(rendered)) => {
                let secret = step.secret || rendered.tag.is_some();
                templar.bind(name, &rendered, secret);
                facts.push((name.clone(), rendered, secret));
            }
            Ok(None) => {}
            Err(error) => return Item::failed(error.to_string(), &step.origin),
        }
    }
    let mut result = plan::empty(&step.origin);
    insert(&mut result, "changed", boolean(false, &step.origin));
    insert(&mut result, "failed", boolean(false, &step.origin));
    insert(&mut result, "skipped", boolean(false, &step.origin));
    Item {
        status: Status::Ok,
        reason: None,
        result,
        changes: Vec::new(),
        diff: Vec::new(),
        label: None,
        facts,
    }
}

fn data_field<'a>(data: &'a Data, key: &str) -> Option<&'a Data> {
    match data {
        Data::Map(entries) => entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

fn all(templar: &Templar<'_>, conditions: &[Node]) -> Result<Option<bool>, String> {
    if conditions.is_empty() {
        return Ok(None);
    }
    for condition in conditions {
        let (value, _) = templar
            .condition(condition)
            .map_err(|error| error.to_string())?;
        if !value {
            return Ok(Some(false));
        }
    }
    Ok(Some(true))
}

impl Item {
    fn failed(message: String, origin: &Origin) -> Self {
        let mut result = plan::empty(origin);
        insert(&mut result, "changed", boolean(false, origin));
        insert(&mut result, "failed", boolean(true, origin));
        insert(&mut result, "skipped", boolean(false, origin));
        insert(&mut result, "msg", text(&message, origin));
        Self {
            status: Status::Failed,
            reason: Some(message),
            result,
            changes: Vec::new(),
            diff: Vec::new(),
            label: None,
            facts: Vec::new(),
        }
    }

    fn skipped(reason: String, origin: &Origin) -> Self {
        let mut result = plan::empty(origin);
        insert(&mut result, "changed", boolean(false, origin));
        insert(&mut result, "failed", boolean(false, origin));
        insert(&mut result, "skipped", boolean(true, origin));
        insert(&mut result, "skip_reason", text(&reason, origin));
        Self {
            status: Status::Skipped,
            reason: Some(reason),
            result,
            changes: Vec::new(),
            diff: Vec::new(),
            label: None,
            facts: Vec::new(),
        }
    }
}

fn label(templar: &Templar<'_>, step: &Step, item: &Node, secret: bool) -> String {
    if secret {
        return "hidden".to_owned();
    }
    let shown = step
        .label
        .as_ref()
        .and_then(|label| templar.render(label).ok().flatten())
        .unwrap_or_else(|| item.clone());
    let mut out = compact(&shown.value);
    if out.chars().count() > LABEL_WIDTH {
        out = out.chars().take(LABEL_WIDTH).collect::<String>() + "…";
    }
    out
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

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "true or false",
        Value::Int(_) | Value::Float(_) => "a number",
        Value::Str(_) => "text",
        Value::List(_) => "a list",
        Value::Map(_) => "a map",
    }
}

fn node(value: Value, origin: &Origin) -> Node {
    Node {
        value,
        tag: None,
        origin: origin.clone(),
    }
}

fn boolean(flag: bool, origin: &Origin) -> Node {
    node(Value::Bool(flag), origin)
}

fn text(content: &str, origin: &Origin) -> Node {
    node(Value::Str(content.to_owned()), origin)
}

fn insert(target: &mut Node, key: &str, value: Node) {
    if let Value::Map(entries) = &mut target.value {
        entries.insert(key.to_owned(), value);
    }
}

fn field<'a>(target: &'a Node, key: &str) -> Option<&'a Value> {
    match &target.value {
        Value::Map(entries) => entries.get(key).map(|node| &node.value),
        _ => None,
    }
}

fn to_node(data: &Data, origin: &Origin) -> Node {
    let value = match data {
        Data::Null => Value::Null,
        Data::Bool(flag) => Value::Bool(*flag),
        Data::Int(number) => Value::Int(*number),
        Data::Float(number) => Value::Float(*number),
        Data::Str(content) => Value::Str(content.clone()),
        Data::Bytes(bytes) => Value::Str(String::from_utf8_lossy(bytes).into_owned()),
        Data::List(items) => Value::List(items.iter().map(|item| to_node(item, origin)).collect()),
        Data::Map(entries) => Value::Map(
            entries
                .iter()
                .map(|(key, item)| (key.clone(), to_node(item, origin)))
                .collect(),
        ),
    };
    node(value, origin)
}

fn retried(result: &Node) -> String {
    match field(result, "attempts") {
        Some(Value::Int(attempts)) if *attempts > 1 => format!(" after {attempts} attempts"),
        _ => String::new(),
    }
}

fn details(result: &Node, secret: bool) -> Vec<String> {
    if secret {
        return vec!["    output hidden because the task is secret".to_owned()];
    }
    let output = ["stderr", "stdout"]
        .into_iter()
        .find_map(|key| match field(result, key) {
            Some(Value::Str(content)) if !content.is_empty() => Some(content.as_str()),
            _ => None,
        });
    let Some(output) = output else {
        return Vec::new();
    };
    let all: Vec<&str> = output.lines().collect();
    let skipped = all.len().saturating_sub(SHOWN_LINES);
    let mut lines: Vec<String> = all
        .iter()
        .skip(skipped)
        .map(|line| format!("    | {line}"))
        .collect();
    if skipped > 0 {
        lines.insert(0, format!("    | … {skipped} earlier lines"));
    }
    lines
}

fn say(line: &str) {
    let _ = writeln!(std::io::stdout().lock(), "{line}");
}

fn connection_for<'a>(
    host: &'a mut Host,
    user: Option<&str>,
    agents: &Agents,
) -> Result<&'a mut Connection, String> {
    let Some(user) = user else {
        return host
            .connection
            .as_mut()
            .ok_or_else(|| "not connected".to_owned());
    };
    if !host.elevated.iter().any(|(known, _)| known == user) {
        let connection = Connection::open_as(&host.transport, agents, Some(user))?;
        host.elevated.push((user.to_owned(), connection));
    }
    host.elevated
        .iter_mut()
        .find(|(known, _)| known == user)
        .map(|(_, connection)| connection)
        .ok_or_else(|| "the become agent is gone".to_owned())
}

#[cfg(test)]
mod tests {
    use super::utc;

    #[test]
    fn times_are_shown_in_utc() {
        assert_eq!(utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(utc(951_782_400), "2000-02-29 00:00 UTC");
        assert_eq!(utc(1_798_000_000), "2026-12-23 04:26 UTC");
    }
}
