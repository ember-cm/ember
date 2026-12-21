use std::io::Write;
use std::time::Instant;

use ember_protocol::{Data, Request};

use crate::connection::{Agents, Connection, Destination, Transport};
use crate::plan::{Plan, Step};

const SHOWN_LINES: usize = 20;

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub check: bool,
    pub diff: bool,
}

struct Host {
    name: String,
    connection: Option<Connection>,
    unreachable: Option<String>,
    ok: usize,
    changed: usize,
    skipped: usize,
    failed: usize,
}

enum Outcome {
    Done {
        changed: bool,
        failed: bool,
        skipped: Option<String>,
        changes: Vec<String>,
        data: Data,
    },
    Refused(String),
    Lost(String),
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
        let count = play.hosts.first().map_or(0, |host| host.steps.len());
        for index in 0..count {
            let mut active: Vec<(&mut Host, &Step)> = hosts
                .iter_mut()
                .filter(|host| host.connection.is_some())
                .filter_map(|host| {
                    let step = play
                        .hosts
                        .iter()
                        .find(|planned| planned.host == host.name)
                        .and_then(|planned| planned.steps.get(index))?;
                    Some((host, step))
                })
                .collect();
            let Some((_, first)) = active.first() else {
                break;
            };
            let same = active.iter().all(|(_, step)| step.name == first.name);
            say(&format!(
                "task {}  ({})",
                if same { &first.name } else { &first.title },
                first.origin
            ));
            let outcomes = execute(&mut active, options.check);
            for ((host, step), outcome) in active.into_iter().zip(outcomes) {
                for line in record(host, step, outcome, width, options.diff) {
                    say(&line);
                }
            }
        }
    }
    let mut lines = vec![format!(
        "\nsummary after {:.1} s{}",
        started.elapsed().as_secs_f64(),
        if options.check { " (check mode)" } else { "" }
    )];
    let mut troubled = 0;
    for host in hosts {
        let name = format!("{:width$}", host.name);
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
        if host.failed > 0 {
            troubled += 1;
        }
        lines.push(format!(
            "  {name}  ok {}  changed {}  skipped {}  failed {}",
            host.ok, host.changed, host.skipped, host.failed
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
    let opened: Vec<Result<Connection, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = destinations
            .iter()
            .map(|destination| {
                let transport = Transport::to((*destination).clone());
                scope.spawn(move || Connection::open(&transport, agents))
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
        let (connection, unreachable) = match result {
            Ok(connection) => (Some(connection), None),
            Err(error) => {
                say(&format!("unreachable: {error}"));
                (None, Some(error))
            }
        };
        hosts.push(Host {
            name: destination.name.clone(),
            connection,
            unreachable,
            ok: 0,
            changed: 0,
            skipped: 0,
            failed: 0,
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

fn execute(active: &mut [(&mut Host, &Step)], check: bool) -> Vec<Outcome> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = active
            .iter_mut()
            .map(|(host, step)| {
                let connection = host.connection.as_mut();
                let step: &Step = step;
                scope.spawn(move || match connection {
                    Some(connection) => call(connection, step, check),
                    None => Outcome::Lost("not connected".to_owned()),
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| Outcome::Lost("the task thread failed".to_owned()))
            })
            .collect()
    })
}

fn call(connection: &mut Connection, step: &Step, check: bool) -> Outcome {
    let request = Request::Module {
        name: step.module.clone(),
        args: step.args.clone(),
        check,
    };
    match connection.call(&request) {
        Ok(Ok(reply)) => match reply.data.unpack() {
            Ok(data) => Outcome::Done {
                changed: reply.changed,
                failed: reply.failed,
                skipped: reply.skipped,
                changes: reply.changes,
                data,
            },
            Err(error) => Outcome::Lost(format!("the agent sent broken data: {error}")),
        },
        Ok(Err(failure)) => Outcome::Refused(failure.message),
        Err(error) => Outcome::Lost(error),
    }
}

fn record(host: &mut Host, step: &Step, outcome: Outcome, width: usize, diff: bool) -> Vec<String> {
    let name = format!("{:width$}", host.name);
    match outcome {
        Outcome::Done {
            failed: false,
            skipped: Some(reason),
            ..
        } => {
            host.skipped += 1;
            vec![format!("  {name}  skipped: {reason}")]
        }
        Outcome::Done {
            failed: false,
            changed,
            changes,
            ..
        } => {
            let mut lines = vec![if changed {
                host.changed += 1;
                format!("  {name}  changed")
            } else {
                host.ok += 1;
                format!("  {name}  ok")
            }];
            if diff && !step.secret {
                lines.extend(changes.iter().map(|change| format!("    ~ {change}")));
            }
            lines
        }
        Outcome::Done { data, .. } => {
            stop(host);
            let mut lines = vec![match field(&data, "rc") {
                Some(Data::Int(rc)) => format!("  {name}  failed with exit code {rc}"),
                _ => format!("  {name}  failed"),
            }];
            lines.extend(details(&data, step.secret));
            lines
        }
        Outcome::Refused(message) => {
            stop(host);
            let message = if step.secret {
                "the reason is hidden because the task is secret".to_owned()
            } else {
                message
            };
            vec![format!("  {name}  failed: {message}")]
        }
        Outcome::Lost(message) => {
            host.unreachable = Some(message.clone());
            host.connection = None;
            vec![format!("  {name}  unreachable: {message}")]
        }
    }
}

fn stop(host: &mut Host) {
    host.failed += 1;
    if let Some(connection) = host.connection.take() {
        let _ = connection.close();
    }
}

fn details(data: &Data, secret: bool) -> Vec<String> {
    if secret {
        return vec!["    output hidden because the task is secret".to_owned()];
    }
    let output = ["stderr", "stdout", "msg"]
        .into_iter()
        .find_map(|key| text(data, key).filter(|text| !text.is_empty()));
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

fn field<'a>(data: &'a Data, key: &str) -> Option<&'a Data> {
    match data {
        Data::Map(entries) => entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

fn text<'a>(data: &'a Data, key: &str) -> Option<&'a str> {
    match field(data, key) {
        Some(Data::Str(text)) => Some(text),
        _ => None,
    }
}

fn say(line: &str) {
    let _ = writeln!(std::io::stdout().lock(), "{line}");
}
