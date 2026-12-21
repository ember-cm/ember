use std::io::Write;
use std::time::Instant;

use ember_model::{Map, Node, Origin, Value};
use ember_protocol::{Data, Request};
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
}

struct Host {
    name: String,
    connection: Option<Connection>,
    unreachable: Option<String>,
    pending: Vec<String>,
    notified: std::collections::BTreeSet<usize>,
    registered: Vec<(String, Node, bool)>,
    tally: Tally,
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
                    if host.pending.contains(&info.key) {
                        host.notified.insert(info.index);
                    }
                }
            }
        }
        for step in &play.steps {
            if step.flush {
                flush(play, &mut hosts, options, width);
            } else {
                execute(play, step, &mut hosts, options, width);
            }
        }
        flush(play, &mut hosts, options, width);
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
        let ignored = if tally.ignored > 0 {
            format!("  ignored {}", tally.ignored)
        } else {
            String::new()
        };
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
    let opened: Vec<Result<(Connection, Vec<String>), String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = destinations
            .iter()
            .map(|destination| {
                let transport = Transport::to((*destination).clone());
                let name = destination.name.clone();
                scope.spawn(move || {
                    let mut connection = Connection::open(&transport, agents)?;
                    let pending = pending(&mut connection, &[], &[]).map_err(|error| {
                        format!("{name}: cannot read pending handlers: {error}")
                    })?;
                    Ok((connection, pending))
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
        let (connection, pending, unreachable) = match result {
            Ok((connection, pending)) => (Some(connection), pending, None),
            Err(error) => {
                say(&format!("unreachable: {error}"));
                (None, Vec::new(), Some(error))
            }
        };
        hosts.push(Host {
            name: destination.name.clone(),
            connection,
            unreachable,
            registered: Vec::new(),
            pending,
            notified: std::collections::BTreeSet::new(),
            tally: Tally::default(),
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

fn flush(play: &PlayPlan, hosts: &mut [Host], options: Options, width: usize) {
    for handler in &play.handlers {
        execute(play, handler, hosts, options, width);
    }
}

fn execute(play: &PlayPlan, step: &Step, hosts: &mut [Host], options: Options, width: usize) {
    let index = step.handler.as_ref().map(|info| info.index);
    let mut active: Vec<(&mut Host, &HostPlan)> = hosts
        .iter_mut()
        .filter(|host| host.connection.is_some())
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
                scope.spawn(move || perform(host, vars, step, options, width))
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

fn pending(
    connection: &mut Connection,
    add: &[String],
    clear: &[String],
) -> Result<Vec<String>, String> {
    let request = Request::Pending {
        add: add.to_vec(),
        clear: clear.to_vec(),
    };
    let reply = connection
        .call(&request)?
        .map_err(|failure| failure.message)?;
    match reply.data.unpack().map_err(|error| error.to_string())? {
        Data::List(items) => Ok(items
            .into_iter()
            .filter_map(|item| match item {
                Data::Str(key) => Some(key),
                _ => None,
            })
            .collect()),
        _ => Err("the agent sent an unexpected list of pending handlers".to_owned()),
    }
}

fn perform(host: &mut Host, vars: &Map, step: &Step, options: Options, width: usize) -> Report {
    let shown = format!("{:width$}", host.name);
    let Some(connection) = host.connection.as_mut() else {
        return Report {
            name: step.title.clone(),
            lines: Vec::new(),
            lost: Some("not connected".to_owned()),
        };
    };
    let templar = Templar::new(vars);
    for (name, node, secret) in &host.registered {
        templar.bind(name, node, *secret);
    }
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
            (Status::Ok, _) => "ok".to_owned(),
            (Status::Changed, _) => "changed".to_owned(),
            (Status::Skipped, reason) => {
                format!("skipped: {}", reason.as_deref().unwrap_or("nothing to do"))
            }
            (Status::Failed, reason) => {
                let ignored = if step.ignore_errors { " (ignored)" } else { "" };
                match field(&item.result, "rc") {
                    Some(Value::Int(rc)) => format!("failed{ignored} with exit code {rc}"),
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
    if status == Status::Changed && !step.notifies.is_empty() {
        host.notified.extend(step.notifies.iter().copied());
        if !options.check {
            if let Some(connection) = host.connection.as_mut() {
                if let Err(message) = pending(connection, &step.notify_keys, &[]) {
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
            host.pending.retain(|key| *key != info.key);
            if let Some(connection) = host.connection.as_mut() {
                if let Err(message) = pending(connection, &[], std::slice::from_ref(&info.key)) {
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
        Status::Failed => {
            tally.failed += 1;
            if let Some(connection) = host.connection.take() {
                let _ = connection.close();
            }
        }
    }
    Report {
        name,
        lines,
        lost: None,
    }
}

fn run_item(
    templar: &Templar<'_>,
    step: &Step,
    connection: &mut Connection,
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
    let (name, bytes) = match &transfer {
        Some(prepared) => (
            ember_modules::copy::NAME,
            ember_protocol::to_body(&prepared.args).map_err(|error| error.to_string()),
        ),
        None => (
            step.module.as_str(),
            ember_modules::prepare(&step.module, &args).map_err(|error| error.to_string()),
        ),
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
        changes: reply.changes,
        diff,
        label: None,
    })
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
