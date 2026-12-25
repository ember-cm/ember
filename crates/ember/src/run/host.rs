use std::time::{Duration, Instant};

use ember_model::{Node, Origin, Shape};
use ember_protocol::{Data, Notice, Request};

use crate::connection::{Agents, Become, Build, Connection, Destination, Transport};
use crate::plan::{self, Plan, PlayPlan, Step};
use crate::report::{Earlier, Fate, Tally};
use crate::show;

use super::Options;
use super::value::data_field;
use crate::data::to_node;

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

#[derive(Clone, Debug)]
pub(super) enum Registered {
    Known { value: Node, secret: bool },
    Unknown(Shape),
}

pub(super) struct Host {
    pub(super) name: String,
    pub(super) connection: Option<Connection>,
    parked: Option<Connection>,
    pub(super) blocked: Vec<bool>,
    pub(super) unreachable: Option<String>,
    pub(super) project: String,
    pub(super) pending: Vec<Pending>,
    pub(super) notified: std::collections::BTreeSet<usize>,
    pub(super) registered: Vec<(String, Registered)>,
    gathered: bool,
    transport: Transport,
    build: Build,
    elevated: Vec<((String, Become), Connection)>,
    pub(super) tally: Tally,
    pub(super) unwind: Option<Unwind>,
    pub(super) rescuing: Vec<usize>,
    pub(super) takes_part: bool,
    pub(super) left_out: bool,
    pub(super) halted: bool,
    pub(super) helper: bool,
    pub(super) ended: bool,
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
        for connection in [self.connection.take(), self.parked.take()]
            .into_iter()
            .flatten()
        {
            if let Err(error) = connection.close() {
                problem.get_or_insert(error);
            }
        }
        problem
    }

    pub(super) fn troubled(&self) -> bool {
        self.connection.is_none() || self.blocked.contains(&true)
    }

    pub(super) fn park(&mut self) {
        if let Some(connection) = self.connection.take() {
            self.parked = Some(connection);
        }
    }

    pub(super) fn enter(&mut self, play: usize, needs: &[usize]) -> Option<usize> {
        let blocking = needs
            .iter()
            .copied()
            .find(|&needed| self.blocked.get(needed).copied().unwrap_or(false));
        if blocking.is_some() {
            self.skip(play);
        } else if self.connection.is_none()
            && !self.left_out
            && !self.halted
            && self.unreachable.is_none()
        {
            self.connection = self.parked.take();
        }
        blocking
    }

    pub(super) fn skip(&mut self, play: usize) {
        if let Some(flag) = self.blocked.get_mut(play) {
            *flag = true;
        }
        self.park();
    }

    pub(super) fn leave(&mut self, play: usize, took_part: bool) {
        if took_part
            && self.connection.is_none()
            && let Some(flag) = self.blocked.get_mut(play)
        {
            *flag = true;
        }
    }

    pub(super) fn register(&mut self, name: &str, registered: Registered) {
        self.registered.retain(|(known, _)| known != name);
        self.registered.push((name.to_owned(), registered));
    }

    pub(super) fn reset(&mut self) {
        self.tally = Tally::default();
        self.registered.retain(|(name, _)| name == "facts");
        self.notified.clear();
        self.unwind = None;
        self.rescuing.clear();
        self.takes_part = true;
        self.blocked.fill(false);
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

    pub(super) fn rebooted(
        &mut self,
        agents: &Agents,
        before: &str,
        timeout: Duration,
    ) -> Result<(), String> {
        let _ = self.close();
        let deadline = Instant::now() + timeout;
        let transport = self.transport.patient(10);
        let mut last = "it did not go down".to_owned();
        while Instant::now() < deadline {
            transport.end_shared();
            std::thread::sleep(Duration::from_secs(2));
            let mut connection = match Connection::open_as(&transport, agents, None, self.build) {
                Ok(connection) => connection,
                Err(error) => {
                    last = error;
                    continue;
                }
            };
            match boot(&mut connection) {
                Ok(boot) if boot != before => {
                    self.connection = Some(connection);
                    return Ok(());
                }
                Ok(_) => last = "it did not go down".to_owned(),
                Err(error) => last = error,
            }
            let _ = connection.close();
        }
        Err(format!(
            "the host did not come back within {} s after the reboot: {last}",
            timeout.as_secs()
        ))
    }

    pub(super) fn halt(&mut self) {
        self.halted = true;
        for connection in [self.connection.take(), self.parked.take()]
            .into_iter()
            .flatten()
        {
            let _ = connection.close();
        }
    }

    pub(super) fn stop(&mut self) {
        self.unwind = None;
        self.rescuing.clear();
        self.tally.failed += 1;
        self.park();
    }

    pub(super) fn joins(&mut self, step: &Step) -> bool {
        let inside = |id: usize| step.frames.iter().any(|frame| frame.id == id);
        self.rescuing.retain(|id| inside(*id));
        if let Some(Unwind::Reraise { frame, outer }) = &self.unwind
            && !inside(*frame)
        {
            let outer = outer.clone();
            self.unwind = None;
            self.fail_at(&outer);
            if self.connection.is_none() {
                return false;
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

fn build_for(plan: &Plan, name: &str) -> Build {
    let external = plan.plays.iter().any(|play| {
        play.hosts.iter().any(|planned| planned.host == name)
            && play
                .steps
                .iter()
                .chain(&play.handlers)
                .any(|step| step.external.is_some())
    });
    if external {
        Build::Modules
    } else {
        Build::Plain
    }
}

pub(super) fn connect(plan: &Plan, agents: &Agents) -> Vec<Host> {
    let mut destinations: Vec<&Destination> = Vec::new();
    let planned = plan
        .plays
        .iter()
        .flat_map(|play| &play.hosts)
        .map(|planned| &planned.destination);
    for destination in planned.chain(&plan.helpers) {
        if !destinations
            .iter()
            .any(|known| known.name == destination.name)
        {
            destinations.push(destination);
        }
    }
    let started = Instant::now();
    type Opened = (
        Connection,
        Vec<Pending>,
        Vec<((String, Become), Connection)>,
    );
    let transports: Vec<Transport> = destinations
        .iter()
        .map(|destination| Transport::to((*destination).clone()))
        .collect();
    crate::connection::open_jumps(&transports);
    let opened: Vec<Result<Opened, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = destinations
            .iter()
            .zip(&transports)
            .map(|(destination, transport)| {
                let name = destination.name.clone();
                let build = build_for(plan, &name);
                let project = plan.project.id.as_str();
                let mut users: Vec<&(String, Become)> = Vec::new();
                for planned in plan.plays.iter().flat_map(|play| &play.hosts) {
                    if planned.host == name {
                        for user in &planned.users {
                            if !users.contains(&user) {
                                users.push(user);
                            }
                        }
                    }
                }
                scope.spawn(move || {
                    let mut connection = Connection::open_as(transport, agents, None, build)?;
                    let pending = pending(&mut connection, project, &[], &[]).map_err(|error| {
                        format!("{name}: cannot read pending handlers: {error}")
                    })?;
                    let opened: Vec<Result<Connection, String>> = std::thread::scope(|inner| {
                        let handles: Vec<_> = users
                            .iter()
                            .map(|(user, method)| {
                                inner.spawn(move || {
                                    Connection::open_as(
                                        &transport.becoming(*method),
                                        agents,
                                        Some(user),
                                        build,
                                    )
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
                    for (user, opened) in users.into_iter().zip(opened) {
                        elevated.push((user.clone(), opened?));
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
    for ((destination, transport), result) in destinations.into_iter().zip(transports).zip(opened) {
        let (connection, pending, elevated, unreachable) = match result {
            Ok((connection, pending, elevated)) => (Some(connection), pending, elevated, None),
            Err(error) => {
                show::unreachable(&error);
                (None, Vec::new(), Vec::new(), Some(error))
            }
        };
        hosts.push(Host {
            name: destination.name.clone(),
            connection,
            parked: None,
            blocked: vec![false; plan.plays.len()],
            unreachable,
            registered: Vec::new(),
            gathered: false,
            transport,
            build: build_for(plan, &destination.name),
            elevated,
            project: plan.project.id.clone(),
            pending,
            notified: std::collections::BTreeSet::new(),
            tally: Tally::default(),
            unwind: None,
            rescuing: Vec::new(),
            takes_part: true,
            left_out: false,
            halted: false,
            ended: false,
            helper: plan
                .helpers
                .iter()
                .any(|helper| helper.name == destination.name),
        });
    }
    let reached = hosts
        .iter()
        .filter(|host| host.connection.is_some())
        .count();
    show::connected(reached, hosts.len(), started.elapsed());
    hosts
}

pub(super) fn gather(play: &PlayPlan, batch: &[&str], hosts: &mut [Host], width: usize) {
    let started = Instant::now();
    let mut wanted: Vec<&mut Host> = hosts
        .iter_mut()
        .filter(|host| {
            host.connection.is_some() && !host.gathered && batch.contains(&host.name.as_str())
        })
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
    let mut lost = Vec::new();
    for (host, result) in wanted.into_iter().zip(results) {
        match result {
            Ok(facts) => {
                host.gathered = true;
                host.register(
                    "facts",
                    Registered::Known {
                        value: facts,
                        secret: false,
                    },
                );
            }
            Err(message) => {
                lost.push((host.name.clone(), message.clone()));
                host.unreachable = Some(message);
                host.connection = None;
            }
        }
    }
    show::facts(count, started.elapsed(), &lost, width);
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

pub(super) fn review(plan: &Plan, hosts: &mut [Host], options: Options, print: bool) {
    let width = options.width;
    let mut earlier = Vec::new();
    let mut problems = Vec::new();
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
            let fate = if runs {
                Fate::Runs
            } else if covered {
                forget.push(entry.notice.clone());
                Fate::Forgotten {
                    check: options.check,
                }
            } else {
                Fate::Stays
            };
            earlier.push(Earlier {
                host: host.name.clone(),
                notified: entry.notified,
                handler: entry.notice.clone(),
                fate,
            });
        }
        if forget.is_empty() || options.check {
            continue;
        }
        host.pending.retain(|entry| !forget.contains(&entry.notice));
        let project = host.project.clone();
        if let Some(connection) = host.connection.as_mut()
            && let Err(message) = pending(connection, &project, &[], &forget)
        {
            problems.push((host.name.clone(), message));
        }
    }
    if print {
        show::earlier(&earlier, &problems, width);
    }
}

pub(super) fn connection_for<'a>(
    host: &'a mut Host,
    user: Option<&str>,
    method: Option<Become>,
    agents: &Agents,
) -> Result<&'a mut Connection, String> {
    let Some(user) = user else {
        return host
            .connection
            .as_mut()
            .ok_or_else(|| "not connected".to_owned());
    };
    let key = (
        user.to_owned(),
        method.unwrap_or_else(|| host.transport.becomes()),
    );
    if !host.elevated.iter().any(|(known, _)| *known == key) {
        let transport = host.transport.becoming(key.1);
        let connection = Connection::open_as(&transport, agents, Some(user), host.build)?;
        host.elevated.push((key.clone(), connection));
    }
    host.elevated
        .iter_mut()
        .find(|(known, _)| *known == key)
        .map(|(_, connection)| connection)
        .ok_or_else(|| "the become agent is gone".to_owned())
}

fn boot(connection: &mut Connection) -> Result<String, String> {
    let args = ember_modules::reboot::RebootArgs {
        pre_reboot_delay: 0,
        post_reboot_delay: 0,
        reboot_timeout: 1,
    };
    let request = Request::Module {
        name: ember_modules::reboot::NAME.to_owned(),
        args: ember_protocol::to_body(&args).map_err(|error| error.to_string())?,
        check: true,
        timeout: None,
    };
    let reply = connection
        .call(&request)?
        .map_err(|failure| failure.message)?;
    let data = reply
        .data
        .unpack()
        .map_err(|error| format!("the agent sent broken data: {error}"))?;
    match data_field(&data, "boot") {
        Some(Data::Str(boot)) => Ok(boot.clone()),
        _ => Err("the agent did not say when the host started".to_owned()),
    }
}
