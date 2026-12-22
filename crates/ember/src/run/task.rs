use std::time::Instant;

use ember_model::{Map, Node, Origin, Value};
use ember_protocol::{Change, Data, Failure, Reply, Request, Skip};
use ember_template::Templar;

use crate::connection::{Agents, Connection};
use crate::plan::{self, Step};
use crate::show::{self, Report, Shown, Status};

use super::Options;
use super::host::{Host, connection_for, pending};
use super::value::{boolean, compact, data_field, field, insert, kind, node, text, to_node};

const SHOWN_LINES: usize = 20;

const LABEL_WIDTH: usize = 60;

struct Item {
    status: Status,
    reason: Option<String>,
    result: Node,
    changes: Vec<Change>,
    pub(super) diff: Vec<String>,
    label: Option<String>,
    pub(super) facts: Vec<(String, Node, bool)>,
    unknown: bool,
    hidden: bool,
}

pub(super) fn perform(
    host: &mut Host,
    vars: &Map,
    hostvars: &std::sync::Arc<ember_template::Hosts>,
    agents: &Agents,
    step: &Step,
    options: Options,
) -> Report {
    let started = Instant::now();
    let run_check = options.check;
    let options = Options {
        check: step.check_mode.unwrap_or(options.check),
        ..options
    };
    if host.connection.is_none() {
        return lost_report(&host.name, &step.title, "not connected".to_owned());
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
    if let Some(message) = lost {
        return lost_report(&host.name, &name, message);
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
    let mut shown_items = Vec::new();
    if items.is_empty() {
        shown_items.push(Shown {
            status: Status::Skipped,
            text: "skipped: the loop has no items".to_owned(),
            label: None,
            changes: Vec::new(),
            diff: Vec::new(),
            details: Vec::new(),
            message: None,
            unknown: false,
            hidden: false,
        });
    }
    for item in &items {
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
        let message = match (item.status, &item.reason) {
            (Status::Ok, Some(message)) if step.module == plan::DEBUG => Some(message.clone()),
            _ => None,
        };
        shown_items.push(Shown {
            status: item.status,
            text,
            label: item.label.clone(),
            changes: if step.secret {
                Vec::new()
            } else {
                item.changes.clone()
            },
            diff: if options.diff && !step.secret {
                item.diff.clone()
            } else {
                Vec::new()
            },
            details: if item.status == Status::Failed {
                details(&item.result, step.secret)
            } else {
                Vec::new()
            },
            message,
            unknown: item.unknown,
            hidden: item.hidden,
        });
    }
    let mut problems = Vec::new();
    let project = host.project.clone();
    if status == Status::Changed && !step.notifies.is_empty() {
        host.notified.extend(step.notifies.iter().copied());
        if !options.check {
            if let Some(connection) = host.connection.as_mut() {
                if let Err(message) = pending(connection, &project, &step.notices, &[]) {
                    problems.push(format!(
                        "could not remember the notified handlers: {message}"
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
                    problems.push(format!("could not clear the pending handler: {message}"));
                }
            }
        }
    }
    let origins = if status == Status::Failed && !step.ignore_errors {
        origins(&templar, step, vars)
    } else {
        Vec::new()
    };
    let tally = &mut host.tally;
    if status == Status::Skipped && shown_items.iter().any(|item| item.unknown) {
        tally.unknown += 1;
    }
    match status {
        Status::Ok => tally.ok += 1,
        Status::Changed => tally.changed += 1,
        Status::Skipped => tally.skipped += 1,
        Status::Failed if step.ignore_errors => tally.ignored += 1,
        Status::Failed => host.fail_at(&step.frames),
    }
    Report {
        host: host.name.clone(),
        name,
        status,
        items: shown_items,
        problems,
        lost: None,
        elapsed: started.elapsed(),
        origins,
    }
}

pub(super) fn lost_report(host: &str, name: &str, message: String) -> Report {
    Report {
        host: host.to_owned(),
        name: name.to_owned(),
        status: Status::Failed,
        items: Vec::new(),
        problems: Vec::new(),
        lost: Some(message),
        elapsed: std::time::Duration::ZERO,
        origins: Vec::new(),
    }
}

fn origins(templar: &Templar<'_>, step: &Step, vars: &Map) -> Vec<show::Source> {
    let mut paths = templar.references(&step.args);
    if let Some(items) = &step.items {
        paths.extend(templar.references(items));
    }
    for condition in &step.when {
        if let Value::Str(expression) = &condition.value {
            paths.extend(templar.condition_references(expression));
        }
    }
    let mut found: Vec<show::Source> = Vec::new();
    for path in paths {
        let mut parts = path.split('.');
        let Some(mut node) = parts.next().and_then(|name| vars.get(name)) else {
            continue;
        };
        let mut reached = vec![path.split('.').next().unwrap_or_default()];
        for part in parts {
            match &node.value {
                Value::Map(entries) => match entries.get(part) {
                    Some(next) => {
                        node = next;
                        reached.push(part);
                    }
                    None => break,
                },
                _ => break,
            }
        }
        let source = show::Source {
            path: reached.join("."),
            place: format!("{}:{}", node.origin.file, node.origin.line),
        };
        if !found.contains(&source) {
            found.push(source);
        }
    }
    found.truncate(3);
    found
}

enum Target<'a> {
    Remote(&'a mut Connection),
    Local(&'a mut ember_modules::Session),
}

impl Target<'_> {
    pub(super) fn call(&mut self, request: &Request) -> Result<Result<Reply, Failure>, String> {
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
            diff.push("content hidden because it contains secrets".to_owned());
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
    if let Some(skip) = &skipped {
        let reason = skip.reason().to_string();
        insert(&mut result, "skip_reason", text(&reason, &step.origin));
        return Ok(Item {
            status: Status::Skipped,
            reason: Some(reason),
            result,
            changes: Vec::new(),
            diff: Vec::new(),
            label: None,
            facts: Vec::new(),
            unknown: matches!(skip, Skip::Unknown(_)),
            hidden: false,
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
    let hidden = ember_modules::args::secret(&args) && !reply.changes.is_empty();
    Ok(Item {
        status,
        reason,
        result,
        hidden,
        changes: if hidden { Vec::new() } else { reply.changes },
        diff,
        label: None,
        facts: Vec::new(),
        unknown: false,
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
        unknown: false,
        hidden: false,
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
        unknown: false,
        hidden: false,
    }
}

pub(super) fn all(templar: &Templar<'_>, conditions: &[Node]) -> Result<Option<bool>, String> {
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
    pub(super) fn failed(message: String, origin: &Origin) -> Self {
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
            unknown: false,
            hidden: false,
        }
    }

    pub(super) fn skipped(reason: String, origin: &Origin) -> Self {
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
            unknown: false,
            hidden: false,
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

fn retried(result: &Node) -> String {
    match field(result, "attempts") {
        Some(Value::Int(attempts)) if *attempts > 1 => format!(" after {attempts} attempts"),
        _ => String::new(),
    }
}

fn details(result: &Node, secret: bool) -> Vec<String> {
    if secret {
        return vec!["output hidden because the task is secret".to_owned()];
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
        .map(|line| format!("| {line}"))
        .collect();
    if skipped > 0 {
        lines.insert(0, format!("| … {skipped} earlier lines"));
    }
    lines
}
