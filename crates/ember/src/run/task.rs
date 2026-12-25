use std::time::Instant;

use ember_model::{Map, Node, Origin, Shape, Value};
use ember_protocol::{Data, Failure as Refused, Reply, Request, Skip as Skipped, Text};
use ember_template::Templar;

use crate::connection::{Agents, Connection};
use crate::plan::{self, Step};
use crate::report::{
    Changes, Condition, Diff, Entry, Failure, Label, Outcome, Problem, Report, Said, Seen, Skip,
    Source, Status, Unmet,
};
use crate::show;

use super::Options;
use super::host::{Host, Registered, connection_for, pending};
use super::value::{boolean, compact, data_field, field, insert, kind, node, text};
use crate::data::to_node;

struct Item {
    entry: Entry,
    result: Node,
    facts: Vec<(String, Registered)>,
}

pub(super) enum Via<'a> {
    Own,
    Local,
    Other(&'a mut Host),
}

pub(super) fn perform(
    host: &mut Host,
    mut via: Via<'_>,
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
    let layered = match plan::step_vars(vars, step) {
        Ok(layered) => layered,
        Err(error) => return lost_report(&host.name, &step.title, error.to_string()),
    };
    let vars = layered.as_ref().unwrap_or(vars);
    let templar = Templar::new(vars)
        .running()
        .with_hosts(std::sync::Arc::clone(hostvars));
    for (name, registered) in &host.registered {
        match registered {
            Registered::Known { value, secret } => templar.bind(name, value, *secret),
            Registered::Unknown(shape) => templar.bind_shape(name, shape.clone()),
        }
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
    let shown_host = host.name.clone();
    let local = matches!(via, Via::Local);
    let elsewhere = !matches!(via, Via::Own);
    let connection = user.and_then(|user| match &mut via {
        Via::Other(other) if other.connection.is_none() => Err(format!(
            "cannot delegate to `{}`: it is not connected",
            other.name
        )),
        Via::Other(other) => connection_for(other, user.as_deref(), step.method, agents),
        _ => connection_for(host, user.as_deref(), step.method, agents),
    });
    match connection {
        Err(message) => items.push(Item::error(message, &step.origin)),
        Ok(connection) => {
            let mut session = ember_modules::Session::default();
            let mut target = if local {
                Target::Local(&mut session)
            } else {
                Target::Remote(connection)
            };
            let connection = &mut target;
            templar.forget_shapes();
            match &step.items {
                None => match run_item(&templar, step, connection, options, &shown_host) {
                    Ok(item) => items.push(item),
                    Err(message) => lost = Some(message),
                },
                Some(list) => match templar.render(list) {
                    _ if templar.used_shapes() => items.push(reads_unknown(&templar, step)),
                    Err(error) => items.push(Item::error(error.to_string(), &step.origin)),
                    Ok(None) => {}
                    Ok(Some(Node {
                        value: Value::List(values),
                        tag,
                        ..
                    })) => {
                        let secret = step.secret || tag.is_some();
                        match loop_items(
                            &templar,
                            step,
                            &values,
                            secret,
                            connection,
                            options,
                            &shown_host,
                        ) {
                            Ok(done) => items = done,
                            Err(message) => lost = Some(message),
                        }
                    }
                    Ok(Some(other)) => items.push(Item::error(
                        format!("`loop` must be a list, not {}", kind(&other.value)),
                        &step.origin,
                    )),
                },
            }
        }
    }
    if step.module == ember_modules::reboot::NAME {
        for item in items
            .iter_mut()
            .filter(|item| item.status() == Status::Changed)
        {
            let waited = if options.check || elsewhere {
                Ok(0)
            } else {
                reboot(host, agents, &templar, step, item)
            };
            if let Value::Map(entries) = &mut item.result.value {
                entries.shift_remove("boot");
            }
            match waited {
                Ok(seconds) => {
                    insert(&mut item.result, "rebooted", boolean(true, &step.origin));
                    insert(
                        &mut item.result,
                        "elapsed",
                        node(Value::Int(seconds), &step.origin),
                    );
                }
                Err(message) => {
                    lost.get_or_insert(message);
                }
            }
        }
    }
    if let Some(message) = lost {
        return lost_report(&host.name, &name, message);
    }
    let status = if items.iter().any(|item| item.status() == Status::Failed) {
        Status::Failed
    } else if items.iter().any(|item| item.status() == Status::Changed) {
        Status::Changed
    } else if items.iter().all(|item| item.status() == Status::Skipped) {
        Status::Skipped
    } else {
        Status::Ok
    };
    for item in &items {
        for (name, registered) in &item.facts {
            host.register(name, registered.clone());
        }
    }
    let unknown =
        status == Status::Skipped && items.iter().any(|item| item.entry.outcome.unknown());
    if unknown
        && plan::sets_facts(&step.module)
        && let Value::Map(entries) = &step.args.value
    {
        for name in entries.keys() {
            host.register(name, Registered::Unknown(Shape::Unknown));
        }
    }
    if let Some(register) = &step.register
        && unknown
    {
        host.register(register, Registered::Unknown(step.result_shape()));
    } else if let Some(register) = &step.register {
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
        host.register(
            register,
            Registered::Known {
                value,
                secret: step.secret,
            },
        );
    }
    let mut entries: Vec<Entry> = items
        .into_iter()
        .map(|item| {
            let mut entry = item.entry;
            entry.output = output(&item.result, entry.outcome.status() == Status::Failed);
            if step.secret && entry.outcome == Outcome::Changed {
                entry.changes = Changes::Hidden;
            }
            entry
        })
        .collect();
    if entries.is_empty() {
        entries.push(Entry::new(Outcome::Skipped(Skip::NoItems)));
    }
    let mut problems = Vec::new();
    let project = host.project.clone();
    if status == Status::Changed && !step.notifies.is_empty() {
        host.notified.extend(step.notifies.iter().copied());
        if !options.check
            && let Some(connection) = host.connection.as_mut()
            && let Err(message) = pending(connection, &project, &step.notices, &[])
        {
            problems.push(Problem::NotRemembered(message));
        }
    }
    if let (Some(info), false) = (&step.handler, status == Status::Failed) {
        host.notified.remove(&info.index);
        if !options.check {
            host.pending.retain(|entry| entry.notice != info.notice());
            if let Some(connection) = host.connection.as_mut()
                && let Err(message) = pending(connection, &project, &[], &[info.notice()])
            {
                problems.push(Problem::NotCleared(message));
            }
        }
    }
    let sources = if status == Status::Failed && !step.ignore_errors {
        sources(&templar, step, vars)
    } else {
        Vec::new()
    };
    let tally = &mut host.tally;
    match status {
        Status::Skipped if unknown => tally.unknown += 1,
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
        entries,
        problems,
        lost: None,
        elapsed: started.elapsed(),
        sources,
    }
}

fn reboot(
    host: &mut Host,
    agents: &Agents,
    templar: &Templar<'_>,
    step: &Step,
    item: &Item,
) -> Result<i64, String> {
    let Some(Value::Str(before)) = field(&item.result, "boot").cloned() else {
        return Err("the agent did not say when the host started".to_owned());
    };
    let args = templar
        .render(&step.args)
        .map_err(|error| error.to_string())?
        .ok_or("the reboot arguments are gone")?;
    let args = ember_modules::reboot::from_node(&args).map_err(|error| error.message)?;
    let started = Instant::now();
    host.rebooted(
        agents,
        &before,
        std::time::Duration::from_secs(args.reboot_timeout),
    )?;
    std::thread::sleep(std::time::Duration::from_secs(args.post_reboot_delay));
    Ok(i64::try_from(started.elapsed().as_secs()).unwrap_or(i64::MAX))
}

pub(super) fn lost_report(host: &str, name: &str, message: String) -> Report {
    Report {
        host: host.to_owned(),
        name: name.to_owned(),
        status: Status::Failed,
        entries: Vec::new(),
        problems: Vec::new(),
        lost: Some(message),
        elapsed: std::time::Duration::ZERO,
        sources: Vec::new(),
    }
}

fn sources(templar: &Templar<'_>, step: &Step, vars: &Map) -> Vec<Source> {
    let mut paths = templar.references(&step.args);
    if let Some(items) = &step.items {
        paths.extend(templar.references(items));
    }
    for condition in &step.when {
        if let Value::Str(expression) = &condition.value {
            paths.extend(templar.condition_references(expression));
        }
    }
    let mut found: Vec<Source> = Vec::new();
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
        let source = Source {
            path: reached.join("."),
            place: match node.origin.line {
                0 => node.origin.file.to_string(),
                line => format!("{}:{line}", node.origin.file),
            },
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
    pub(super) fn call(&mut self, request: &Request) -> Result<Result<Reply, Refused>, String> {
        match self {
            Self::Remote(connection) => connection.call(request),
            Self::Local(session) => {
                match request {
                    Request::Module {
                        name,
                        args,
                        check,
                        timeout,
                    } => Ok(ember_modules::process::within(*timeout, || {
                        session.run(name, args, *check)
                    })
                    .map(Reply::from)
                    .map_err(|message| Refused { message })),
                    _ => Err("only modules run on localhost".to_owned()),
                }
            }
        }
    }

    fn send(&mut self, request: &Request) -> Result<u32, String> {
        match self {
            Self::Remote(connection) => connection.send(request),
            Self::Local(_) => Err("requests to localhost are not queued".to_owned()),
        }
    }

    fn answer(&mut self, id: u32) -> Result<Result<Reply, Refused>, String> {
        match self {
            Self::Remote(connection) => connection.answer(id),
            Self::Local(_) => Err("requests to localhost are not queued".to_owned()),
        }
    }

    fn upload_file(&mut self, hash: &str, path: &std::path::Path) -> Result<(), String> {
        match self {
            Self::Remote(connection) => connection.upload_file(hash, path),
            Self::Local(_) => Err("files are not uploaded to localhost".to_owned()),
        }
    }

    fn upload_code(&mut self, hash: &str, path: &std::path::Path) -> Result<(), String> {
        match self {
            Self::Remote(connection) => connection.upload_code(hash, path),
            Self::Local(_) => Err("external modules do not run on localhost yet".to_owned()),
        }
    }

    fn arch(&self) -> Result<&str, String> {
        match self {
            Self::Remote(connection) => Ok(&connection.arch),
            Self::Local(_) => Err("external modules do not run on localhost yet".to_owned()),
        }
    }
}

fn run_item(
    templar: &Templar<'_>,
    step: &Step,
    connection: &mut Target<'_>,
    options: Options,
    host: &str,
) -> Result<Item, String> {
    let mut item = attempt(templar, step, connection, options)?;
    if step.until.is_empty() || item.status() == Status::Skipped {
        return Ok(item);
    }
    let Some(register) = &step.register else {
        return Ok(item);
    };
    let mut attempts = 1;
    let mut before: Option<Unmet> = None;
    loop {
        templar.bind(register, &item.result, step.secret);
        let mut unmet = None;
        for condition in &step.until {
            match templar.condition(condition) {
                Ok((true, _)) => {}
                Ok((false, _)) => {
                    let seen = seen(templar, condition, step.secret);
                    unmet = Some(Unmet::Still(condition_of(condition), seen));
                    break;
                }
                Err(error) => {
                    unmet = Some(Unmet::Error(error.to_string()));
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
        item.entry.attempts = attempts;
        let Some(unmet) = unmet else {
            return Ok(item);
        };
        if options.check {
            let skip = Skip::WouldRetry {
                unmet,
                retries: step.retries,
            };
            return Ok(item.settle(Outcome::Skipped(skip), &step.origin));
        }
        if attempts > step.retries as usize {
            let failure = Failure::Retries { unmet, attempts };
            return Ok(item.settle(Outcome::Failed(failure), &step.origin));
        }
        let tries = step.retries as usize + 1;
        let at = show::Try {
            step,
            host,
            width: options.width,
            attempt: attempts,
            tries,
        };
        show::retry(&at, &unmet, before.as_ref());
        before = Some(unmet);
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
    match prepare(templar, step, connection, options)? {
        Prepared::Done(item) => Ok(*item),
        Prepared::Ready(outgoing) => {
            let answer = connection.call(&outgoing.request)?;
            complete(templar, step, connection, options, *outgoing, answer)
        }
    }
}

const IN_FLIGHT: usize = 32 * 1024;

fn loop_items(
    templar: &Templar<'_>,
    step: &Step,
    values: &[Node],
    secret: bool,
    target: &mut Target<'_>,
    options: Options,
    host: &str,
) -> Result<Vec<Item>, String> {
    let bind = |index: usize| {
        let value = values.get(index)?;
        templar.bind(&step.loop_var, value, secret);
        if let Some(index_var) = &step.index_var {
            templar.bind(index_var, &plan::int(index, &step.origin), false);
        }
        Some(value)
    };
    let finish = |mut item: Item, index: usize, value: &Node| {
        item.entry.label = Some(label(templar, step, value, secret));
        insert(&mut item.result, &step.loop_var, value.clone());
        if let Some(index_var) = &step.index_var {
            insert(&mut item.result, index_var, plan::int(index, &step.origin));
        }
        item
    };
    let completion = |index: usize,
                      answer: Result<Reply, Refused>,
                      outgoing: Outgoing,
                      target: &mut Target<'_>|
     -> Result<Item, String> {
        let value = bind(index).ok_or("a loop item is gone")?;
        let item = complete(templar, step, target, options, outgoing, answer)?;
        Ok(finish(item, index, value))
    };
    let mut items: Vec<Option<Item>> = values.iter().map(|_| None).collect();
    let pipelined =
        step.until.is_empty() && step.external.is_none() && matches!(target, Target::Remote(_));
    let mut waiting: Vec<(usize, Box<Outgoing>, u32)> = Vec::new();
    let mut in_flight = 0;
    for index in 0..values.len() {
        let Some(value) = bind(index) else { break };
        let outgoing = if pipelined {
            match prepare(templar, step, target, options)? {
                Prepared::Done(item) => Err(*item),
                Prepared::Ready(outgoing) => Ok(outgoing),
            }
        } else {
            Err(run_item(templar, step, target, options, host)?)
        };
        let outgoing = match outgoing {
            Ok(outgoing) => outgoing,
            Err(item) => {
                if let Some(slot) = items.get_mut(index) {
                    *slot = Some(finish(item, index, value));
                }
                continue;
            }
        };
        let size = match &outgoing.request {
            Request::Module { args, .. } => args.len(),
            _ => 0,
        };
        if in_flight + size > IN_FLIGHT {
            drain(&mut waiting, &mut items, target, &completion)?;
            in_flight = 0;
        }
        let id = target.send(&outgoing.request)?;
        in_flight += size;
        waiting.push((index, outgoing, id));
    }
    drain(&mut waiting, &mut items, target, &completion)?;
    Ok(items.into_iter().flatten().collect())
}

type Completion<'a> =
    dyn Fn(usize, Result<Reply, Refused>, Outgoing, &mut Target<'_>) -> Result<Item, String> + 'a;

fn drain(
    waiting: &mut Vec<(usize, Box<Outgoing>, u32)>,
    items: &mut [Option<Item>],
    target: &mut Target<'_>,
    completion: &Completion<'_>,
) -> Result<(), String> {
    let mut answers = Vec::with_capacity(waiting.len());
    for (_, _, id) in waiting.iter() {
        answers.push(target.answer(*id)?);
    }
    for ((index, outgoing, _), answer) in waiting.drain(..).zip(answers) {
        let item = completion(index, answer, *outgoing, target)?;
        if let Some(slot) = items.get_mut(index) {
            *slot = Some(item);
        }
    }
    Ok(())
}

enum Prepared {
    Done(Box<Item>),
    Ready(Box<Outgoing>),
}

struct Outgoing {
    request: Request,
    args: Node,
    transfer: Option<crate::transfer::Prepared>,
    archive: Option<crate::transfer::Archive>,
}

fn prepare(
    templar: &Templar<'_>,
    step: &Step,
    connection: &mut Target<'_>,
    options: Options,
) -> Result<Prepared, String> {
    let done = |item| Ok(Prepared::Done(Box::new(item)));
    templar.forget_shapes();
    for condition in &step.when {
        match templar.condition(condition) {
            _ if templar.used_shapes() => return done(reads_unknown(templar, step)),
            Ok((true, _)) => {}
            Ok((false, _)) => {
                let skip = Skip::Condition(condition_of(condition));
                return done(Item::skipped(skip, &step.origin));
            }
            Err(error) => return done(Item::error(error.to_string(), &step.origin)),
        }
    }
    if plan::sets_facts(&step.module) {
        return done(set_facts(templar, step));
    }
    if step.meta.is_some() {
        return done(Item::new(
            Outcome::Ok(None),
            plan::empty(&step.origin),
            &step.origin,
        ));
    }
    if plan::ACTIONS.contains(&step.module.as_str()) {
        let item = action(templar, step, options.check);
        if templar.used_shapes() {
            return done(reads_unknown(templar, step));
        }
        return done(item);
    }
    let args = match templar.render(&step.args) {
        _ if templar.used_shapes() => return done(reads_unknown(templar, step)),
        Ok(rendered) => rendered.unwrap_or_else(|| plan::empty(&step.args.origin)),
        Err(error) => return done(Item::error(error.to_string(), &step.origin)),
    };
    if let Some(external) = &step.external {
        return run_external(templar, step, external, &args, connection, options)
            .map(|item| Prepared::Done(Box::new(item)));
    }
    let transfer = if crate::transfer::handles(&step.module) {
        match crate::transfer::prepare(templar, step, &args, options.diff) {
            Ok(prepared) => Some(prepared),
            Err(error) => return done(Item::error(error.to_string(), &step.origin)),
        }
    } else {
        None
    };
    let archive = if step.module == ember_modules::unpack::NAME {
        match crate::transfer::archive(step, &args) {
            Ok(archive) => archive,
            Err(message) => return done(Item::error(message, &step.origin)),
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
                    ember_modules::command::with_environment(&step.module, &args, pairs)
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
        Err(message) => return done(Item::error(message, &step.origin)),
    };
    Ok(Prepared::Ready(Box::new(Outgoing {
        request: Request::Module {
            name: name.to_owned(),
            args: bytes,
            check: options.check,
            timeout: step.timeout,
        },
        args,
        transfer,
        archive,
    })))
}

fn complete(
    templar: &Templar<'_>,
    step: &Step,
    connection: &mut Target<'_>,
    options: Options,
    outgoing: Outgoing,
    answer: Result<Reply, Refused>,
) -> Result<Item, String> {
    let Outgoing {
        mut request,
        args,
        transfer,
        archive,
    } = outgoing;
    let mut answer = answer;
    let mut uploaded = false;
    let (reply, mut data) = loop {
        let reply = match answer {
            Ok(reply) => reply,
            Err(failure) => return Ok(Item::error(failure.message, &step.origin)),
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
                        return Ok(Item::error(message, &step.origin));
                    }
                    uploaded = true;
                    answer = connection.call(&request)?;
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
                    name: ember_modules::copy::NAME.to_owned(),
                    args: ember_protocol::to_body(&full).map_err(|error| error.to_string())?,
                    check: options.check,
                    timeout: step.timeout,
                };
                answer = connection.call(&request)?;
            }
            (_, true) => return Err("the agent asked for content twice".to_owned()),
            (_, false) => break (reply, data),
        }
    };
    let mut diff = None;
    if let (Some(prepared), true) = (&transfer, options.diff && reply.changed && !step.secret) {
        if prepared.secret {
            diff = Some(Diff::Hidden);
        } else {
            let before = match (data_field(&data, "before"), data_field(&data, "created")) {
                (Some(Data::Str(before)), _) => Some(before.clone()),
                (_, Some(Data::Bool(true))) => Some(String::new()),
                _ => None,
            };
            diff = before.map(|before| {
                crate::transfer::diff(&before, &prepared.content, &prepared.args.dest)
            });
        }
    }
    if let Data::Map(entries) = &mut data {
        entries.retain(|(key, _)| key != "before" && key != "created");
    }
    settle(templar, step, &args, reply, data, diff)
}

fn settle(
    templar: &Templar<'_>,
    step: &Step,
    args: &Node,
    reply: Reply,
    data: Data,
    diff: Option<Diff>,
) -> Result<Item, String> {
    let mut result = to_node(&ember_modules::registered(&step.module, data), &step.origin);
    if let Some(skipped) = reply.skipped {
        let skip = match skipped {
            Skipped::Because(reason) => Skip::Module(reason),
            Skipped::Unknown(reason) => Skip::Unknown(reason),
        };
        return Ok(Item::new(Outcome::Skipped(skip), result, &step.origin));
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
    let outcome = match (failed, changed) {
        (true, _) => Outcome::Failed(failure(&result, reason)),
        (false, true) => Outcome::Changed,
        (false, false) => Outcome::Ok(None),
    };
    let mut item = Item::new(outcome, result, &step.origin);
    item.entry.changes = if ember_modules::args::secret(args) && !reply.changes.is_empty() {
        Changes::Hidden
    } else {
        Changes::Listed(reply.changes)
    };
    item.entry.diff = diff;
    Ok(item)
}

fn run_external(
    templar: &Templar<'_>,
    step: &Step,
    external: &plan::External,
    args: &Node,
    connection: &mut Target<'_>,
    options: Options,
) -> Result<Item, String> {
    let fail = |message: String| Ok(Item::error(message, &step.origin));
    let checked = match external.module.check(&step.module, args) {
        Ok(checked) => checked,
        Err(error) => return fail(error.to_string()),
    };
    let grants = match external.module.capabilities.grant(&checked) {
        Ok(grants) => grants,
        Err(message) => return fail(message),
    };
    let Some(code) = &external.code else {
        return fail(format!("the code of `{}` is not available", step.module));
    };
    let machine = match connection.arch().and_then(|arch| code.machine(arch)) {
        Ok(machine) => machine,
        Err(message) => return fail(message),
    };
    let packed = ember_protocol::Packed::from(crate::data::to_data(&checked));
    let request = Request::External {
        code: machine.hash.clone(),
        module: external.module.name.clone(),
        args: ember_protocol::to_body(&packed).map_err(|error| error.to_string())?,
        check: options.check,
        grants,
        timeout: step.timeout,
    };
    let mut uploaded = false;
    loop {
        let reply = match connection.call(&request)? {
            Ok(reply) => reply,
            Err(failure) => return fail(failure.message),
        };
        let data = reply
            .data
            .clone()
            .unpack()
            .map_err(|error| format!("the agent sent broken data: {error}"))?;
        if !matches!(data_field(&data, "need_code"), Some(Data::Bool(true))) {
            return settle(templar, step, &checked, reply, data, None);
        }
        if uploaded {
            return Err("the agent asked for the module code twice".to_owned());
        }
        if let Err(message) = connection.upload_code(&machine.hash, &machine.path) {
            return fail(message);
        }
        uploaded = true;
    }
}

fn failure(result: &Node, reason: Option<String>) -> Failure {
    let message = match field(result, "msg") {
        Some(Value::Str(message)) => Some(message.clone()),
        _ => None,
    };
    match (field(result, "rc"), reason) {
        (Some(Value::Int(code)), reason) if *code != 0 || reason.is_none() => Failure::Exit {
            code: *code,
            message,
        },
        (_, Some(reason)) => Failure::Error(reason),
        (_, None) => message.map_or(Failure::Unexplained, Failure::Error),
    }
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

fn pause(templar: &Templar<'_>, step: &Step, check: bool) -> Item {
    let origin = &step.origin;
    let (key, given) = match plan::action_field(step, "minutes") {
        Some(given) => ("minutes", given),
        None => match plan::action_field(step, "seconds") {
            Some(given) => ("seconds", given),
            None => return Item::error("`pause` needs `seconds` or `minutes`".to_owned(), origin),
        },
    };
    let seconds = match templar.render(given) {
        Ok(Some(rendered)) => plan::pause_seconds(&rendered, key),
        Ok(None) => Err(format!("`{key}` has no value")),
        Err(error) => Err(error.to_string()),
    };
    match seconds {
        Ok(seconds) => {
            let started = Instant::now();
            let said = if check {
                Some(Said::Shown(format!("check mode does not wait {seconds} s")))
            } else {
                std::thread::sleep(std::time::Duration::from_secs(seconds));
                None
            };
            let mut item = Item::new(Outcome::Ok(said), plan::empty(origin), origin);
            let elapsed = i64::try_from(started.elapsed().as_secs()).unwrap_or(i64::MAX);
            insert(
                &mut item.result,
                "elapsed",
                node(Value::Int(elapsed), origin),
            );
            item
        }
        Err(message) => Item::error(message, origin),
    }
}

fn action(templar: &Templar<'_>, step: &Step, check: bool) -> Item {
    let said = |key: &str| -> Result<Option<Said>, String> {
        let Some(node) = plan::action_field(step, key) else {
            return Ok(None);
        };
        match templar.render(node) {
            Ok(Some(rendered)) if rendered.tag.is_some() || step.secret => Ok(Some(Said::Hidden)),
            Ok(Some(rendered)) => Ok(Some(Said::Shown(match rendered.value {
                Value::Str(text) => text,
                other => compact(&other),
            }))),
            Ok(None) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    };
    let origin = &step.origin;
    match step.module.as_str() {
        plan::PAUSE => pause(templar, step, check),
        plan::FAIL => match said("msg") {
            Ok(message) => Item::new(
                Outcome::Failed(Failure::Fail(message)),
                plan::empty(origin),
                origin,
            ),
            Err(message) => Item::error(message, origin),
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
                    let value = value.unwrap_or_else(|| node(Value::Null, origin));
                    let shown = if step.secret || value.tag.is_some() {
                        Said::Hidden
                    } else {
                        Said::Shown(match &value.value {
                            Value::Str(text) => text.clone(),
                            other => compact(other),
                        })
                    };
                    let mut item = Item::new(Outcome::Ok(Some(shown)), plan::empty(origin), origin);
                    insert(&mut item.result, "msg", value);
                    item
                }
                Err(error) => Item::error(error.to_string(), origin),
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
                        let message = said("fail_msg").and_then(|found| match found {
                            Some(found) => Ok(Some(found)),
                            None => said("msg"),
                        });
                        return match message {
                            Ok(message) => Item::new(
                                Outcome::Failed(Failure::Assertion {
                                    condition: condition_of(condition),
                                    message,
                                }),
                                plan::empty(origin),
                                origin,
                            ),
                            Err(error) => Item::error(error, origin),
                        };
                    }
                    Err(error) => return Item::error(error.to_string(), origin),
                }
            }
            match said("success_msg") {
                Ok(message) => Item::new(Outcome::Ok(message), plan::empty(origin), origin),
                Err(error) => Item::error(error, origin),
            }
        }
    }
}

const SEEN_LIMIT: usize = 100;

fn seen(templar: &Templar<'_>, condition: &Node, secret: bool) -> Vec<Seen> {
    let Value::Str(expression) = &condition.value else {
        return Vec::new();
    };
    templar
        .condition_references(expression)
        .into_iter()
        .map(|path| {
            let asked = node(Value::Str(path.clone()), &condition.origin);
            let value = match templar.render(&plan::expression(&asked)) {
                Ok(Some(found)) if secret || found.tag.is_some() => Some(Said::Hidden),
                Ok(Some(found)) => {
                    let shown = match &found.value {
                        Value::Str(text) => format!("{text:?}"),
                        other => compact(other),
                    };
                    Some(Said::Shown(shorten(&shown, SEEN_LIMIT)))
                }
                _ => None,
            };
            Seen { path, value }
        })
        .collect()
}

fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(limit).collect();
    out.push('…');
    out
}

fn condition_of(condition: &Node) -> Condition {
    match &condition.value {
        Value::Str(expression) => Condition::expression(expression),
        _ => Condition::Value,
    }
}

fn set_facts(templar: &Templar<'_>, step: &Step) -> Item {
    let Value::Map(entries) = &step.args.value else {
        return Item::error("`set_fact` takes a map".to_owned(), &step.origin);
    };
    let mut facts = Vec::new();
    for (name, value) in entries {
        match templar.render(value) {
            _ if templar.used_shapes() => return reads_unknown(templar, step),
            Ok(Some(rendered)) => {
                let secret = step.secret || rendered.tag.is_some();
                templar.bind(name, &rendered, secret);
                facts.push((
                    name.clone(),
                    Registered::Known {
                        value: rendered,
                        secret,
                    },
                ));
            }
            Ok(None) => {}
            Err(error) => return Item::error(error.to_string(), &step.origin),
        }
    }
    let mut item = Item::new(Outcome::Ok(None), plan::empty(&step.origin), &step.origin);
    item.facts = facts;
    item
}

fn reads_unknown(templar: &Templar<'_>, step: &Step) -> Item {
    let reason = Text::new()
        .plain("reads ")
        .names(templar.shapes_used())
        .plain(", which check mode could not know");
    Item::skipped(Skip::Unknown(reason), &step.origin)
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
    fn new(outcome: Outcome, mut result: Node, origin: &Origin) -> Self {
        insert(
            &mut result,
            "changed",
            boolean(outcome.status() == Status::Changed, origin),
        );
        insert(
            &mut result,
            "failed",
            boolean(outcome.status() == Status::Failed, origin),
        );
        insert(
            &mut result,
            "skipped",
            boolean(outcome.status() == Status::Skipped, origin),
        );
        match &outcome {
            Outcome::Skipped(skip) => {
                insert(
                    &mut result,
                    "skip_reason",
                    text(&skip.text().to_string(), origin),
                );
            }
            Outcome::Failed(failure) if !matches!(failure, Failure::Exit { .. }) => {
                insert(
                    &mut result,
                    "msg",
                    text(&failure.text().to_string(), origin),
                );
            }
            _ => {}
        }
        Self {
            entry: Entry::new(outcome),
            result,
            facts: Vec::new(),
        }
    }

    fn error(message: String, origin: &Origin) -> Self {
        Self::new(
            Outcome::Failed(Failure::Error(message)),
            plan::empty(origin),
            origin,
        )
    }

    fn skipped(skip: Skip, origin: &Origin) -> Self {
        Self::new(Outcome::Skipped(skip), plan::empty(origin), origin)
    }

    fn status(&self) -> Status {
        self.entry.outcome.status()
    }

    fn settle(self, outcome: Outcome, origin: &Origin) -> Self {
        let mut settled = Self::new(outcome, self.result, origin);
        settled.entry.attempts = self.entry.attempts;
        settled.facts = self.facts;
        settled
    }
}

fn label(templar: &Templar<'_>, step: &Step, item: &Node, secret: bool) -> Label {
    if secret {
        return Label::Hidden;
    }
    let shown = step
        .label
        .as_ref()
        .and_then(|label| templar.render(label).ok().flatten())
        .unwrap_or_else(|| item.clone());
    Label::Shown(compact(&shown.value))
}

fn output(result: &Node, failed: bool) -> Option<String> {
    let text = |key| match field(result, key) {
        Some(Value::Str(content)) if !content.is_empty() => Some(content.as_str()),
        _ => None,
    };
    match (text("stdout"), text("stderr")) {
        (_, Some(stderr)) if failed => Some(stderr.to_owned()),
        (Some(stdout), Some(stderr)) => Some(format!("{}\n{stderr}", stdout.trim_end())),
        (Some(only), None) | (None, Some(only)) => Some(only.to_owned()),
        (None, None) => None,
    }
}
