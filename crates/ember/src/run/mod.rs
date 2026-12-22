use std::io::Write;
use std::time::Instant;

use crate::connection::Agents;
use crate::console::{self, Paint, paint, say};
use crate::plan::{HostPlan, Plan, PlayPlan, Step};
use crate::show::{self, Report};

mod host;
mod task;
mod value;

use host::{Host, connect, gather, review};
use task::{lost_report, perform};

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub check: bool,
    pub diff: bool,
    pub confirm: bool,
}

struct View {
    width: usize,
    single: bool,
    total: usize,
    root: std::path::PathBuf,
}

pub fn run(plan: &Plan, agents: &Agents, options: Options) -> Result<Vec<String>, String> {
    let started = Instant::now();
    if options.check {
        say("check mode: hosts are read, nothing is changed");
    } else if options.confirm {
        say("checking first: nothing is changed until you confirm");
    }
    let mut hosts = connect(plan, agents);
    let view = View {
        width: hosts
            .iter()
            .map(|host| host.name.chars().count())
            .max()
            .unwrap_or(0),
        single: hosts.len() == 1,
        total: plan
            .plays
            .iter()
            .map(|play| play.steps.iter().filter(|step| !step.flush).count())
            .sum(),
        root: plan.project.root.clone(),
    };
    if !options.confirm {
        review(plan, &mut hosts, options, view.width, true);
        pass(plan, &mut hosts, agents, options, &view);
        return finish(hosts, started, options);
    }
    let checking = Options {
        check: true,
        ..options
    };
    review(plan, &mut hosts, checking, view.width, true);
    pass(plan, &mut hosts, agents, checking, &view);
    for line in summary(&hosts, started, checking, &[]) {
        say(&line);
    }
    let ready: Vec<&Host> = hosts
        .iter()
        .filter(|host| host.connection.is_some())
        .collect();
    let changing = ready
        .iter()
        .filter(|host| host.tally.changed > 0 || host.tally.unknown > 0)
        .count();
    let failing = hosts.len() - ready.len();
    if changing == 0 {
        say("\nnothing to change");
        return finish(hosts, started, checking).map(|_| Vec::new());
    }
    let mut question = match ready.as_slice() {
        [only] => format!("\napply the changes to {}?", only.name),
        _ => format!("\napply the changes to {} hosts?", ready.len()),
    };
    if failing > 0 {
        question.push_str(&format!(
            " {failing} host{} that did not pass the check {} left out.",
            if failing == 1 { "" } else { "s" },
            if failing == 1 { "is" } else { "are" }
        ));
    }
    if !ask(&question) {
        for host in &mut hosts {
            host.close();
        }
        return Ok(vec!["nothing was changed".to_owned()]);
    }
    for host in &mut hosts {
        host.left_out = host.connection.is_none() && host.unreachable.is_none();
        host.reset();
        host.forget();
    }
    let started = Instant::now();
    review(plan, &mut hosts, options, view.width, false);
    pass(plan, &mut hosts, agents, options, &view);
    finish(hosts, started, options)
}

fn pass(
    plan: &Plan,
    hosts: &mut [Host],
    agents: &Agents,
    options: Options,
    view: &View,
) {
    let mut count = 0;
    for play in &plan.plays {
        say(&format!(
            "\n{} {}",
            paint(Paint::Dim, "play"),
            paint(Paint::Bold, &play.name)
        ));
        for host in hosts.iter_mut() {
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
        gather(play, hosts, view);
        for step in &play.steps {
            if step.flush {
                flush(play, hosts, agents, options, view);
            } else {
                count += 1;
                console::progress(&title(step), count, view.total);
                execute(play, step, hosts, agents, options, view);
            }
        }
        for host in hosts.iter_mut() {
            if host.unwind.is_some() && host.connection.is_some() {
                host.stop();
            }
            host.rescuing.clear();
        }
        flush(play, hosts, agents, options, view);
    }
    console::idle();
}

fn title(step: &Step) -> String {
    let name = match &step.handler {
        Some(info) => info.name.clone(),
        None => step.title.clone(),
    };
    match &step.role {
        Some(role) => format!("{role} {} {name}", console::symbol(console::Symbol::Role)),
        None => name,
    }
}

fn summary(
    hosts: &[Host],
    started: Instant,
    options: Options,
    closing: &[Option<String>],
) -> Vec<String> {
    let mut lines = vec![format!(
        "\ndone in {}{}",
        console::seconds(started.elapsed()),
        if options.check { " (check mode)" } else { "" }
    )];
    for (index, host) in hosts.iter().enumerate() {
        let name = format!(
            "{:width$}",
            host.name,
            width = hosts
                .iter()
                .map(|host| host.name.chars().count())
                .max()
                .unwrap_or(0)
        );
        if let Some(Some(error)) = closing.get(index) {
            lines.push(format!(
                "  {name}  {}",
                paint(Paint::Failed, &format!("closing failed: {error}"))
            ));
            continue;
        }
        if host.unreachable.is_some() {
            lines.push(format!("  {name}  {}", paint(Paint::Failed, "unreachable")));
            continue;
        }
        if host.left_out {
            lines.push(format!(
                "  {name}  {}",
                paint(Paint::Failed, "left out: it did not pass the check")
            ));
            continue;
        }
        let tally = &host.tally;
        let count = |word: &str, number: usize, tone: Paint| {
            let text = format!("{word} {number}");
            if number > 0 { paint(tone, &text) } else { text }
        };
        let mut line = format!(
            "  {}  {}  {}  {}  {}",
            paint(Paint::Bold, &name),
            count("ok", tally.ok, Paint::Ok),
            count("changed", tally.changed, Paint::Changed),
            count("skipped", tally.skipped, Paint::Dim),
            count("failed", tally.failed, Paint::Failed)
        );
        if tally.ignored > 0 {
            line.push_str(&format!("  ignored {}", tally.ignored));
        }
        if tally.rescued > 0 {
            line.push_str(&format!("  rescued {}", tally.rescued));
        }
        if tally.unknown > 0 {
            line.push_str(&format!(
                "  {}",
                paint(Paint::Unknown, &format!("unknown {}", tally.unknown))
            ));
        }
        lines.push(line);
    }
    lines
}

fn finish(
    mut hosts: Vec<Host>,
    started: Instant,
    options: Options,
) -> Result<Vec<String>, String> {
    let stopped: Vec<bool> = hosts.iter().map(|host| host.connection.is_none()).collect();
    let closing: Vec<Option<String>> = hosts.iter_mut().map(Host::close).collect();
    let lines = summary(&hosts, started, options, &closing);
    let troubled = stopped
        .iter()
        .zip(&closing)
        .filter(|(stopped, closed)| **stopped || closed.is_some())
        .count();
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

fn ask(question: &str) -> bool {
    use std::io::IsTerminal;
    console::idle();
    {
        let mut out = std::io::stdout().lock();
        let _ = write!(out, "{question} [y/N] ");
        let _ = out.flush();
    }
    let mut answer = String::new();
    let read = std::io::stdin().read_line(&mut answer);
    if !std::io::stdin().is_terminal() {
        say(answer.trim());
    }
    match read {
        Ok(0) | Err(_) => false,
        Ok(_) => matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes"),
    }
}

fn flush(
    play: &PlayPlan,
    hosts: &mut [Host],
    agents: &Agents,
    options: Options,
    view: &View,
) {
    for handler in &play.handlers {
        execute(play, handler, hosts, agents, options, view);
    }
}

fn execute(
    play: &PlayPlan,
    step: &Step,
    hosts: &mut [Host],
    agents: &Agents,
    options: Options,
    view: &View,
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
                scope.spawn(move || perform(host, vars, hostvars, agents, step, options))
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle.join().unwrap_or_else(|_| {
                    lost_report("", &step.title, "the task thread failed".to_owned())
                })
            })
            .collect()
    });
    let first = reports.first().map(|report| report.name.as_str());
    let same = reports
        .iter()
        .all(|report| Some(report.name.as_str()) == first);
    let name = first.filter(|_| same).unwrap_or(&step.title).to_owned();
    let header = match &step.handler {
        Some(info) => match &step.role {
            Some(role) => format!("handler {role}.{}", info.name),
            None => format!("handler {}", info.name),
        },
        None => format!("task {name}"),
    };
    let shown_name = match &step.handler {
        Some(info) => info.name.clone(),
        None => name,
    };
    let task = show::Task {
        step,
        header,
        name: shown_name,
        root: &view.root,
        width: view.width,
        single: view.single,
    };
    show::task(&task, &reports);
    for ((host, _), report) in active.iter_mut().zip(reports) {
        if let Some(message) = report.lost {
            host.unreachable = Some(message);
            host.connection = None;
        }
    }
}
