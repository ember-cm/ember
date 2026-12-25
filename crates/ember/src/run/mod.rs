use std::time::Instant;

use crate::connection::Agents;
use crate::plan::{Delegate, HostPlan, Meta, Plan, PlayPlan, Step};
use crate::report::{Ending, Finished, Report};
use crate::show;

mod host;
mod task;
mod value;

use host::{Host, connect, gather, review};
use task::{Via, lost_report, perform};

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub check: bool,
    pub diff: bool,
    pub confirm: bool,
    pub step: bool,
    pub width: usize,
}

struct View {
    single: bool,
    total: usize,
    root: std::path::PathBuf,
    asking: std::cell::Cell<bool>,
}

pub fn run(plan: &Plan, agents: &Agents, options: Options) -> Result<(), String> {
    let started = Instant::now();
    show::start(options.check, options.confirm);
    let mut hosts = connect(plan, agents);
    let options = Options {
        width: hosts
            .iter()
            .map(|host| host.name.chars().count())
            .max()
            .unwrap_or(0),
        ..options
    };
    let view = View {
        single: hosts.iter().filter(|host| !host.helper).count() == 1,
        total: plan
            .plays
            .iter()
            .map(|play| {
                let tasks = play.steps.iter().filter(|step| !step.flush).count();
                tasks * play.hosts.len().div_ceil(play.batch.max(1)).max(1)
            })
            .sum(),
        root: plan.project.root.clone(),
        asking: std::cell::Cell::new(options.step),
    };
    if !options.confirm {
        review(plan, &mut hosts, options, true);
        pass(plan, &mut hosts, agents, options, &view);
        return finish(hosts, started, options);
    }
    let checking = Options {
        check: true,
        ..options
    };
    review(plan, &mut hosts, checking, true);
    pass(plan, &mut hosts, agents, checking, &view);
    show::summary(started.elapsed(), true, &finished(&hosts, &[]));
    let ready: Vec<&Host> = hosts.iter().filter(|host| !host.troubled()).collect();
    let changing = ready
        .iter()
        .filter(|host| host.tally.changed > 0 || host.tally.unknown > 0)
        .count();
    let failing = hosts.len() - ready.len();
    if changing == 0 {
        show::nothing_to_change();
        return close(&mut hosts).1;
    }
    let names: Vec<&str> = ready.iter().map(|host| host.name.as_str()).collect();
    if !show::confirm(&names, failing) {
        for host in &mut hosts {
            host.close();
        }
        show::nothing_changed();
        return Ok(());
    }
    for host in &mut hosts {
        host.left_out = host.troubled() && host.unreachable.is_none();
        if host.left_out {
            host.park();
        }
        host.reset();
        host.forget();
    }
    let started = Instant::now();
    review(plan, &mut hosts, options, false);
    pass(plan, &mut hosts, agents, options, &view);
    finish(hosts, started, options)
}

fn pass(plan: &Plan, hosts: &mut [Host], agents: &Agents, options: Options, view: &View) {
    let mut count = 0;
    for (index, play) in plan.plays.iter().enumerate() {
        let planned = |name: &str| play.hosts.iter().any(|planned| planned.host == name);
        let mut blocked = Vec::new();
        for host in hosts.iter_mut() {
            if let Some(needed) = host.enter(index, &play.needs)
                && let Some(needed) = plan.plays.get(needed)
                && planned(&host.name)
            {
                blocked.push((host.name.clone(), needed.name.as_str()));
            }
        }
        let names: Vec<&str> = play
            .hosts
            .iter()
            .map(|planned| planned.host.as_str())
            .filter(|name| {
                hosts
                    .iter()
                    .any(|host| host.name == *name && host.connection.is_some())
            })
            .collect();
        if names.is_empty() && !blocked.is_empty() && !play.named_needs {
            continue;
        }
        show::play(&play.name);
        if play.named_needs {
            show::blocked(&blocked);
        }
        let took_part: Vec<bool> = hosts
            .iter()
            .map(|host| names.contains(&host.name.as_str()))
            .collect();
        let batches: Vec<&[&str]> = names.chunks(play.batch.max(1)).collect();
        for (number, batch) in batches.iter().enumerate() {
            if batches.len() > 1 {
                show::batch(number + 1, batches.len(), batch);
            }
            let end = run_batch(play, batch, hosts, agents, options, view, &mut count);
            if end == BatchEnd::EndPlay {
                break;
            }
            let unfinished = batches.get(number..).unwrap_or_default().concat();
            let independent = plan
                .plays
                .get(index + 1..)
                .unwrap_or_default()
                .iter()
                .any(|later| later.named_needs);
            if end == BatchEnd::Failed && independent {
                for host in hosts.iter_mut() {
                    if unfinished.contains(&host.name.as_str()) {
                        host.skip(index);
                    }
                }
                break;
            }
            if matches!(end, BatchEnd::Stop | BatchEnd::Failed) {
                let later_plays = index + 1 < plan.plays.len();
                halt(hosts, |host| later_plays || unfinished.contains(&host));
                show::idle();
                return;
            }
        }
        for (host, took_part) in hosts.iter_mut().zip(took_part) {
            host.leave(index, took_part);
        }
    }
    show::idle();
}

fn run_batch(
    play: &PlayPlan,
    batch: &[&str],
    hosts: &mut [Host],
    agents: &Agents,
    options: Options,
    view: &View,
    count: &mut usize,
) -> BatchEnd {
    for host in hosts.iter_mut() {
        host.notified.clear();
        host.ended = false;
        if batch.contains(&host.name.as_str()) {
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
    let started = connected(hosts, batch);
    let mut end = BatchEnd::Next;
    gather(play, batch, hosts, options.width);
    for step in &play.steps {
        let before = connected(hosts, batch);
        if step.flush {
            flush(play, batch, hosts, agents, options, view);
        } else {
            *count += 1;
            show::progress(step, *count, view.total);
            if view.asking.get() {
                match show::ask_step(step) {
                    show::Answer::Run => {}
                    show::Answer::Skip => continue,
                    show::Answer::All => view.asking.set(false),
                }
            }
            let ran = execute(play, batch, step, hosts, agents, options, view);
            match step.meta {
                Some(Meta::EndHost) => {
                    for at in ran {
                        if let Some(host) = hosts.get_mut(at) {
                            host.ended = true;
                        }
                    }
                }
                Some(Meta::EndPlay) if !ran.is_empty() => {
                    for host in hosts.iter_mut() {
                        host.ended = true;
                    }
                    end = BatchEnd::EndPlay;
                }
                _ => {}
            }
        }
        let now = connected(hosts, batch);
        if play.any_errors_fatal && now < started || step.fatal && now < before {
            return BatchEnd::Stop;
        }
        if end == BatchEnd::EndPlay {
            break;
        }
    }
    for host in hosts.iter_mut() {
        if host.unwind.is_some() && host.connection.is_some() {
            host.stop();
        }
        host.rescuing.clear();
    }
    flush(play, batch, hosts, agents, options, view);
    let left = connected(hosts, batch);
    if play.any_errors_fatal && left < started {
        return BatchEnd::Stop;
    }
    if started > 0 && left == 0 {
        return BatchEnd::Failed;
    }
    end
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BatchEnd {
    Next,
    EndPlay,
    Failed,
    Stop,
}

fn connected(hosts: &[Host], batch: &[&str]) -> usize {
    hosts
        .iter()
        .filter(|host| host.connection.is_some() && batch.contains(&host.name.as_str()))
        .count()
}

fn halt(hosts: &mut [Host], unfinished: impl Fn(&str) -> bool) {
    let mut stopped = 0;
    for host in hosts
        .iter_mut()
        .filter(|host| host.connection.is_some() && unfinished(&host.name))
    {
        host.halt();
        stopped += 1;
    }
    show::halted(stopped);
}

fn finished(hosts: &[Host], closing: &[Option<String>]) -> Vec<Finished> {
    hosts
        .iter()
        .enumerate()
        .filter(|(index, host)| {
            !host.helper
                || host.unreachable.is_some()
                || closing.get(*index).is_some_and(Option::is_some)
        })
        .map(|(index, host)| {
            let ending = if let Some(Some(error)) = closing.get(index) {
                Ending::NotClosed(error.clone())
            } else if host.unreachable.is_some() {
                Ending::Unreachable
            } else if host.left_out {
                Ending::LeftOut
            } else if host.halted {
                Ending::Halted(host.tally)
            } else {
                Ending::Done(host.tally)
            };
            Finished {
                host: host.name.clone(),
                ending,
            }
        })
        .collect()
}

fn close(hosts: &mut [Host]) -> (Vec<Finished>, Result<(), String>) {
    let stopped: Vec<bool> = hosts.iter().map(Host::troubled).collect();
    let closing: Vec<Option<String>> = hosts.iter_mut().map(Host::close).collect();
    let troubled = stopped
        .iter()
        .zip(&closing)
        .filter(|(stopped, closed)| **stopped || closed.is_some())
        .count();
    let result = if troubled == 0 {
        Ok(())
    } else {
        Err(format!(
            "{troubled} host{} did not finish",
            if troubled == 1 { "" } else { "s" }
        ))
    };
    (finished(hosts, &closing), result)
}

fn finish(mut hosts: Vec<Host>, started: Instant, options: Options) -> Result<(), String> {
    let elapsed = started.elapsed();
    let (finished, result) = close(&mut hosts);
    show::summary(elapsed, options.check, &finished);
    result
}

fn flush(
    play: &PlayPlan,
    batch: &[&str],
    hosts: &mut [Host],
    agents: &Agents,
    options: Options,
    view: &View,
) {
    for handler in &play.handlers {
        execute(play, batch, handler, hosts, agents, options, view);
    }
}

fn execute(
    play: &PlayPlan,
    batch: &[&str],
    step: &Step,
    hosts: &mut [Host],
    agents: &Agents,
    options: Options,
    view: &View,
) -> Vec<usize> {
    let index = step.handler.as_ref().map(|info| info.index);
    for host in hosts.iter_mut() {
        host.takes_part = index.is_some()
            || (host.connection.is_some()
                && batch.contains(&host.name.as_str())
                && host.joins(step));
    }
    let planned_of = |name: &str| play.hosts.iter().find(|planned| planned.host == name);
    let mut chosen: Vec<(usize, &HostPlan)> = hosts
        .iter()
        .enumerate()
        .filter(|(_, host)| {
            host.connection.is_some()
                && host.takes_part
                && !host.ended
                && batch.contains(&host.name.as_str())
        })
        .filter(|(_, host)| index.is_none_or(|index| host.notified.contains(&index)))
        .filter_map(|(at, host)| Some((at, planned_of(&host.name)?)))
        .collect();
    let others: Vec<usize> = if step.run_once {
        chosen.drain(1..).map(|(at, _)| at).collect()
    } else {
        Vec::new()
    };
    if chosen.is_empty() {
        return Vec::new();
    }
    let elsewhere = chosen.iter().any(|(at, planned)| {
        matches!(planned.delegate(step), Some(Delegate::Host(name))
            if hosts.get(*at).is_some_and(|host| host.name != *name))
    });
    let reports: Vec<Report> = if elsewhere {
        chosen
            .iter()
            .map(|(at, planned)| delegated(hosts, *at, planned, play, step, agents, options))
            .collect()
    } else {
        std::thread::scope(|scope| {
            let handles: Vec<_> =
                hosts
                    .iter_mut()
                    .enumerate()
                    .filter_map(|(at, host)| {
                        let (_, planned) = chosen.iter().find(|(chosen, _)| *chosen == at)?;
                        let via = match planned.delegate(step) {
                            Some(Delegate::Local) => Via::Local,
                            _ => Via::Own,
                        };
                        let vars = &planned.vars;
                        let hostvars = &play.hostvars;
                        Some(scope.spawn(move || {
                            perform(host, via, vars, hostvars, agents, step, options)
                        }))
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
        })
    };
    let task = show::Task::of(step, &view.root, options.width, view.single);
    show::task(&task, &reports);
    let ran: Vec<usize> = chosen
        .iter()
        .zip(&reports)
        .filter(|(_, report)| report.status != crate::report::Status::Skipped)
        .map(|((at, _), _)| *at)
        .collect();
    for ((at, _), report) in chosen.iter().zip(reports) {
        if let (Some(message), Some(host)) = (report.lost, hosts.get_mut(*at)) {
            host.unreachable = Some(message);
            host.connection = None;
        }
    }
    if let Some((first, _)) = chosen.first() {
        share(hosts, *first, &others, step);
    }
    ran
}

fn delegated(
    hosts: &mut [Host],
    at: usize,
    planned: &HostPlan,
    play: &PlayPlan,
    step: &Step,
    agents: &Agents,
    options: Options,
) -> Report {
    let vars = &planned.vars;
    let hostvars = &play.hostvars;
    let target = match planned.delegate(step) {
        Some(Delegate::Host(name)) => hosts.iter().position(|host| host.name == *name),
        _ => None,
    };
    match (target, planned.delegate(step)) {
        (Some(other), _) if other != at => match pair(hosts, at, other) {
            Some((host, other)) => perform(
                host,
                Via::Other(other),
                vars,
                hostvars,
                agents,
                step,
                options,
            ),
            None => lost_report(
                &planned.host,
                &step.title,
                "the host to delegate to is gone".to_owned(),
            ),
        },
        (_, Some(Delegate::Local)) => match hosts.get_mut(at) {
            Some(host) => perform(host, Via::Local, vars, hostvars, agents, step, options),
            None => lost_report(&planned.host, &step.title, "the host is gone".to_owned()),
        },
        _ => match hosts.get_mut(at) {
            Some(host) => perform(host, Via::Own, vars, hostvars, agents, step, options),
            None => lost_report(&planned.host, &step.title, "the host is gone".to_owned()),
        },
    }
}

fn pair(hosts: &mut [Host], first: usize, second: usize) -> Option<(&mut Host, &mut Host)> {
    if first < second {
        let (low, high) = hosts.split_at_mut(second);
        Some((low.get_mut(first)?, high.first_mut()?))
    } else if second < first {
        let (low, high) = hosts.split_at_mut(first);
        Some((high.first_mut()?, low.get_mut(second)?))
    } else {
        None
    }
}

fn share(hosts: &mut [Host], first: usize, others: &[usize], step: &Step) {
    let mut names = crate::plan::set_names(step);
    names.extend(step.register.clone());
    let Some(source) = hosts.get(first) else {
        return;
    };
    let shared: Vec<_> = source
        .registered
        .iter()
        .filter(|(name, _)| names.contains(name))
        .cloned()
        .collect();
    for other in others {
        if let Some(host) = hosts.get_mut(*other) {
            for (name, registered) in &shared {
                host.register(name, registered.clone());
            }
        }
    }
}
