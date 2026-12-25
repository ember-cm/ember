use std::time::Instant;

use crate::connection::Agents;
use crate::plan::{HostPlan, Plan, PlayPlan, Step};
use crate::report::{Ending, Finished, Report};
use crate::show;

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

pub fn run(plan: &Plan, agents: &Agents, options: Options) -> Result<(), String> {
    let started = Instant::now();
    show::start(options.check, options.confirm);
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
            .map(|play| {
                let tasks = play.steps.iter().filter(|step| !step.flush).count();
                tasks * play.hosts.len().div_ceil(play.batch.max(1)).max(1)
            })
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
    show::summary(started.elapsed(), true, &finished(&hosts, &[]));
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
        host.left_out = host.connection.is_none() && host.unreachable.is_none();
        host.reset();
        host.forget();
    }
    let started = Instant::now();
    review(plan, &mut hosts, options, view.width, false);
    pass(plan, &mut hosts, agents, options, &view);
    finish(hosts, started, options)
}

fn pass(plan: &Plan, hosts: &mut [Host], agents: &Agents, options: Options, view: &View) {
    let mut count = 0;
    for (index, play) in plan.plays.iter().enumerate() {
        show::play(&play.name);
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
        let batches: Vec<&[&str]> = names.chunks(play.batch.max(1)).collect();
        for (number, batch) in batches.iter().enumerate() {
            if batches.len() > 1 {
                show::batch(number + 1, batches.len(), batch);
            }
            if !run_batch(play, batch, hosts, agents, options, view, &mut count) {
                let later_plays = index + 1 < plan.plays.len();
                let unfinished = batches.get(number..).unwrap_or_default().concat();
                halt(hosts, |host| later_plays || unfinished.contains(&host));
                show::idle();
                return;
            }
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
) -> bool {
    for host in hosts.iter_mut() {
        host.notified.clear();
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
    gather(play, batch, hosts, view);
    for step in &play.steps {
        if step.flush {
            flush(play, batch, hosts, agents, options, view);
        } else {
            *count += 1;
            show::progress(step, *count, view.total);
            execute(play, batch, step, hosts, agents, options, view);
        }
        if play.any_errors_fatal && connected(hosts, batch) < started {
            return false;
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
    !(play.any_errors_fatal && left < started || started > 0 && left == 0)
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
    let stopped: Vec<bool> = hosts.iter().map(|host| host.connection.is_none()).collect();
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
) {
    let index = step.handler.as_ref().map(|info| info.index);
    for host in hosts.iter_mut() {
        host.takes_part = index.is_some()
            || (host.connection.is_some()
                && batch.contains(&host.name.as_str())
                && host.joins(step));
    }
    let mut active: Vec<(&mut Host, &HostPlan)> = hosts
        .iter_mut()
        .filter(|host| {
            host.connection.is_some() && host.takes_part && batch.contains(&host.name.as_str())
        })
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
    let task = show::Task::of(step, &view.root, view.width, view.single);
    show::task(&task, &reports);
    for ((host, _), report) in active.iter_mut().zip(reports) {
        if let Some(message) = report.lost {
            host.unreachable = Some(message);
            host.connection = None;
        }
    }
}
