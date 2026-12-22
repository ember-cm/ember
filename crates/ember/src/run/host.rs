use std::time::Instant;

use ember_model::{Node, Origin};
use ember_protocol::{Data, Notice, Request};

use crate::connection::{Agents, Connection, Destination, Transport};
use crate::console::{self, say};
use crate::plan::{self, Plan, PlayPlan, Step};

use super::value::{data_field, to_node};
use super::{Options, View};

#[derive(Debug, Default)]
pub(super) struct Tally {
    pub(super) ok: usize,
    pub(super) changed: usize,
    pub(super) skipped: usize,
    pub(super) failed: usize,
    pub(super) ignored: usize,
    pub(super) rescued: usize,
    pub(super) unknown: usize,
}

#[derive(Clone, Debug)]
pub(super) enum Unwind {
    To {
        frame: usize,
        rescue: bool,
    },
    Reraise {
        frame: usize,
        outer: Vec<plan::Frame>,
    },
}

pub(super) struct Host {
    pub(super) name: String,
    pub(super) connection: Option<Connection>,
    pub(super) unreachable: Option<String>,
    pub(super) project: String,
    pub(super) pending: Vec<Pending>,
    pub(super) notified: std::collections::BTreeSet<usize>,
    pub(super) registered: Vec<(String, Node, bool)>,
    gathered: bool,
    transport: Transport,
    elevated: Vec<(String, Connection)>,
    pub(super) tally: Tally,
    pub(super) unwind: Option<Unwind>,
    pub(super) rescuing: Vec<usize>,
    pub(super) takes_part: bool,
    pub(super) left_out: bool,
}

impl Host {
    pub(super) fn fail_at(&mut self, frames: &[plan::Frame]) {
        match plan::catcher(frames) {
            Some((frame, rescue)) => self.unwind = Some(Unwind::To { frame, rescue }),
            None => self.stop(),
        }
    }

    pub(super) fn close(&mut self) -> Option<String> {
        let mut problem = None;
        for (_, connection) in std::mem::take(&mut self.elevated) {
            if let Err(error) = connection.close() {
                problem.get_or_insert(error);
            }
        }
        if let Some(connection) = self.connection.take() {
            if let Err(error) = connection.close() {
                problem.get_or_insert(error);
            }
        }
        problem
    }

    pub(super) fn reset(&mut self) {
        self.tally = Tally::default();
        self.registered.retain(|(name, _, _)| name == "facts");
        self.notified.clear();
        self.unwind = None;
        self.rescuing.clear();
        self.takes_part = true;
    }

    pub(super) fn forget(&mut self) {
        let connections = self
            .connection
            .iter_mut()
            .chain(self.elevated.iter_mut().map(|(_, connection)| connection));
        for connection in connections {
            let _ = connection.call(&Request::Forget);
        }
    }

    pub(super) fn stop(&mut self) {
        self.unwind = None;
        self.rescuing.clear();
        self.tally.failed += 1;
        if let Some(connection) = self.connection.take() {
            let _ = connection.close();
        }
    }

    pub(super) fn joins(&mut self, step: &Step) -> bool {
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

pub(super) fn connect(plan: &Plan, agents: &Agents) -> Vec<Host> {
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
            left_out: false,
        });
    }
    let reached = hosts
        .iter()
        .filter(|host| host.connection.is_some())
        .count();
    say(&format!(
        "connected to {reached} of {} hosts in {}",
        hosts.len(),
        console::seconds(started.elapsed())
    ));
    hosts
}

pub(super) fn gather(play: &PlayPlan, hosts: &mut [Host], view: &View) {
    let width = view.width;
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
    if console::verbose() {
        say(&format!(
            "facts from {count} host{} in {}",
            if count == 1 { "" } else { "s" },
            console::seconds(started.elapsed())
        ));
    }
    for line in lines {
        say(&line);
    }
}

pub(super) fn facts(connection: &mut Connection) -> Result<Node, String> {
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

#[derive(Debug)]
pub(super) struct Pending {
    pub(super) notice: Notice,
    pub(super) notified: i64,
}

pub(super) fn pending(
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

pub(super) fn review(plan: &Plan, hosts: &mut [Host], options: Options, width: usize, print: bool) {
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
    if print && !lines.is_empty() {
        say("\nhandlers notified by earlier runs that did not finish");
        for line in lines {
            say(&line);
        }
    }
}

pub(super) fn shown(notice: &Notice) -> String {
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

pub(super) fn connection_for<'a>(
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
