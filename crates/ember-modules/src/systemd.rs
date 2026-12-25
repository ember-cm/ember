use ember_protocol::{Change, Text};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use ember_model::{Error, Node, Value};
use ember_protocol::Data;
use serde::{Deserialize, Serialize};

use crate::args::text;
use crate::{Outcome, map};
use ember_model::closest;

pub const NAME: &str = "systemd";
pub const ARGUMENTS: &[&str] = &["name", "state", "enabled", "daemon_reload"];
const LATER: &[&str] = &["masked", "scope", "no_block", "force", "daemon_reexec"];
const STATES: &str = "started, stopped, restarted, reloaded";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Started,
    Stopped,
    Restarted,
    Reloaded,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub name: Option<String>,
    pub state: Option<State>,
    pub enabled: Option<bool>,
    pub daemon_reload: bool,
}

pub fn from_node(node: &Node) -> Result<Args, Error> {
    let Value::Map(entries) = &node.value else {
        return Err(Error::new(
            node.origin.clone(),
            "`systemd` needs a map of arguments",
        ));
    };
    let mut args = Args::default();
    for (key, value) in entries {
        match key.as_str() {
            "name" => {
                let name = text(value, "name")?;
                if name.is_empty() || name.starts_with('-') || name.contains(char::is_whitespace) {
                    return Err(Error::new(
                        value.origin.clone(),
                        format!("`{name}` is not a unit name"),
                    ));
                }
                args.name = Some(name);
            }
            "state" => {
                args.state = Some(match text(value, "state")?.as_str() {
                    "started" => State::Started,
                    "stopped" => State::Stopped,
                    "restarted" => State::Restarted,
                    "reloaded" => State::Reloaded,
                    other => {
                        return Err(Error::new(
                            value.origin.clone(),
                            format!("`state` cannot be `{other}`"),
                        )
                        .hint(format!("it is one of {STATES}")));
                    }
                });
            }
            "enabled" => args.enabled = Some(flag(value, "enabled")?),
            "daemon_reload" => args.daemon_reload = flag(value, "daemon_reload")?,
            other if LATER.contains(&other) => {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("`{other}` is not supported yet"),
                ));
            }
            other => {
                let error = Error::new(
                    value.origin.clone(),
                    format!("`systemd` has no argument `{other}`"),
                );
                return Err(match closest(other, ARGUMENTS) {
                    Some(near) => error.hint(format!("did you mean `{near}`?")),
                    None => error.hint(format!("its arguments are {}", ARGUMENTS.join(", "))),
                });
            }
        }
    }
    if args.name.is_none() && (args.state.is_some() || args.enabled.is_some()) {
        return Err(Error::new(
            node.origin.clone(),
            "`systemd` needs `name` with `state` or `enabled`",
        ));
    }
    if args.state.is_none() && args.enabled.is_none() && !args.daemon_reload {
        return Err(Error::new(
            node.origin.clone(),
            "`systemd` needs `state`, `enabled` or `daemon_reload`",
        ));
    }
    Ok(args)
}

fn flag(node: &Node, path: &str) -> Result<bool, Error> {
    match node.value {
        Value::Bool(flag) => Ok(flag),
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{path}` must be true or false"),
        )),
    }
}

const DROP_IN_DIRS: &[&str] = &[
    "/etc/systemd/system",
    "/run/systemd/system",
    "/usr/local/lib/systemd/system",
    "/usr/lib/systemd/system",
    "/lib/systemd/system",
];

pub fn run(args: &Args, check: bool) -> Result<Outcome, String> {
    let dirs: Vec<PathBuf> = DROP_IN_DIRS.iter().map(PathBuf::from).collect();
    run_in(args, check, &["systemctl"], &dirs)
}

struct Unit {
    id: String,
    load: String,
    active: String,
    file: String,
    stale: bool,
    drop_ins: Vec<String>,
}

fn unloaded_drop_in(unit: &Unit, dirs: &[PathBuf]) -> bool {
    if unit.id.is_empty() {
        return false;
    }
    let mut found = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir.join(format!("{}.d", unit.id))) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "conf")
            {
                found.push(path.display().to_string());
            }
        }
    }
    let loaded = |path: &String| {
        unit.drop_ins.iter().any(|known| {
            known == path || std::fs::canonicalize(known).ok() == std::fs::canonicalize(path).ok()
        })
    };
    found.iter().any(|path| !loaded(path))
}

#[cfg(test)]
fn run_with(args: &Args, check: bool, program: &[&str]) -> Result<Outcome, String> {
    run_in(args, check, program, &[])
}

fn run_in(args: &Args, check: bool, program: &[&str], dirs: &[PathBuf]) -> Result<Outcome, String> {
    let systemctl = Systemctl(program.iter().map(|part| (*part).to_owned()).collect());
    let mut changes = Vec::new();
    let mut changed = false;
    let Some(name) = &args.name else {
        if !check {
            systemctl.call(&["daemon-reload"], None)?;
        }
        changes.push(Change::update("reload", "systemd's unit files"));
        return Ok(outcome(true, changes, map(Vec::new())));
    };
    let unit = systemctl.show(name)?;
    if unit.load == "not-found" {
        if check {
            return Ok(Outcome::unknown(
                Text::new()
                    .plain("the unit ")
                    .name(name)
                    .plain(" does not exist yet"),
            ));
        }
        return Err(format!("unit `{name}` does not exist"));
    }
    if unit.stale || unloaded_drop_in(&unit, dirs) {
        if !check {
            systemctl.call(&["daemon-reload"], None)?;
        }
        changes.push(Change::update(
            "reload",
            Text::new()
                .plain("systemd's unit files because ")
                .name(name)
                .plain(" changed"),
        ));
        changed = true;
    }
    let enabled_before = matches!(unit.file.as_str(), "enabled" | "enabled-runtime");
    let mut enabled_after = enabled_before;
    match args.enabled {
        Some(_) if unit.file == "masked" => return Err(format!("unit `{name}` is masked")),
        Some(true) if !enabled_before && !fixed(&unit.file) => {
            if !check {
                systemctl.call(&["enable"], Some(name))?;
            }
            changes.push(Change::add("enable", Text::new().name(name)));
            changed = true;
            enabled_after = true;
        }
        Some(false) if enabled_before => {
            if !check {
                systemctl.call(&["disable"], Some(name))?;
            }
            changes.push(Change::remove("disable", Text::new().name(name)));
            changed = true;
            enabled_after = false;
        }
        _ => {}
    }
    let active = matches!(unit.active.as_str(), "active" | "activating" | "reloading");
    let action = match args.state {
        Some(State::Started) if !active => Some("start"),
        Some(State::Stopped) if active => Some("stop"),
        Some(State::Restarted) => Some("restart"),
        Some(State::Reloaded) if active => Some("reload"),
        Some(State::Reloaded) => Some("start"),
        _ => None,
    };
    if let Some(action) = action {
        if !check {
            systemctl.call(&[action, "--no-ask-password"], Some(name))?;
        }
        let unit = Text::new().name(name);
        changes.push(match action {
            "start" => Change::add(action, unit),
            "stop" => Change::remove(action, unit),
            _ => Change::update(action, unit),
        });
        changed = true;
    }
    let active_after = match args.state {
        Some(State::Stopped) => false,
        Some(_) => true,
        None => active,
    };
    let data = map(vec![
        ("name", Data::Str(name.clone())),
        ("active", Data::Bool(active_after)),
        ("enabled", Data::Bool(enabled_after || fixed(&unit.file))),
    ]);
    Ok(outcome(changed, changes, data))
}

fn fixed(file: &str) -> bool {
    matches!(
        file,
        "static" | "indirect" | "generated" | "alias" | "transient" | "linked" | "linked-runtime"
    )
}

fn outcome(changed: bool, changes: Vec<Change>, data: Data) -> Outcome {
    Outcome {
        changed,
        failed: false,
        skipped: None,
        changes,
        data,
    }
}

struct Systemctl(Vec<String>);

impl Systemctl {
    fn show(&self, name: &str) -> Result<Unit, String> {
        let text = self.call(
            &[
                "show",
                "--property=Id,LoadState,ActiveState,UnitFileState,NeedDaemonReload,DropInPaths",
            ],
            Some(name),
        )?;
        let field = |key: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
                .unwrap_or_default()
                .to_owned()
        };
        Ok(Unit {
            id: field("Id"),
            drop_ins: field("DropInPaths")
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
            load: field("LoadState"),
            active: field("ActiveState"),
            file: field("UnitFileState"),
            stale: field("NeedDaemonReload") == "yes",
        })
    }

    fn call(&self, args: &[&str], unit: Option<&str>) -> Result<String, String> {
        let (program, lead) = self
            .0
            .split_first()
            .ok_or_else(|| "no program for systemctl".to_owned())?;
        let mut command = Command::new(program);
        command.args(lead).args(args);
        if let Some(unit) = unit {
            command.arg("--").arg(unit);
        }
        let output = command
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("cannot run `{program}`: {error}"))?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        let shown = std::iter::once("systemctl")
            .chain(args.iter().copied().filter(|arg| !arg.starts_with("--")))
            .chain(unit)
            .collect::<Vec<_>>()
            .join(" ");
        let errors = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let mut message = format!("`{shown}` failed: {errors}");
        if [
            "Access denied",
            "authentication required",
            "Permission denied",
        ]
        .iter()
        .any(|text| errors.contains(text))
        {
            message.push_str(" (run the task with `become: true`)");
        }
        Err(message)
    }
}

#[cfg(test)]
mod tests {

    use super::{Args, State, run_with};

    struct Fake {
        dir: tempfile::TempDir,
    }

    impl Fake {
        fn new(state: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let program = dir.path().join("systemctl");
            std::fs::write(
                &program,
                format!(
                    "#!/bin/sh\necho \"$*\" >> '{log}'\ncase \"$1\" in show) cat '{state}';; fail) exit 1;; esac\n",
                    log = dir.path().join("log").display(),
                    state = dir.path().join("state").display()
                ),
            )
            .unwrap();
            std::fs::write(dir.path().join("state"), state).unwrap();
            Self { dir }
        }

        fn program(&self) -> [String; 2] {
            [
                "sh".to_owned(),
                self.dir.path().join("systemctl").display().to_string(),
            ]
        }

        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.path().join("log"))
                .unwrap_or_default()
                .lines()
                .filter(|line| !line.starts_with("show"))
                .map(str::to_owned)
                .collect()
        }
    }

    fn unit(load: &str, active: &str, file: &str, stale: &str) -> String {
        format!(
            "LoadState={load}\nActiveState={active}\nUnitFileState={file}\nNeedDaemonReload={stale}\n"
        )
    }

    fn args(state: Option<State>, enabled: Option<bool>) -> Args {
        Args {
            name: Some("nginx".to_owned()),
            state,
            enabled,
            daemon_reload: false,
        }
    }

    #[test]
    fn a_stopped_disabled_unit_is_enabled_then_started() {
        let fake = Fake::new(&unit("loaded", "inactive", "disabled", "no"));
        let outcome = run_with(
            &args(Some(State::Started), Some(true)),
            false,
            &fake.program().each_ref().map(String::as_str),
        )
        .unwrap();
        assert!(outcome.changed);
        assert_eq!(outcome.changes, ["enable `nginx`", "start `nginx`"]);
        assert_eq!(
            fake.calls(),
            ["enable -- nginx", "start --no-ask-password -- nginx"]
        );
    }

    #[test]
    fn a_running_enabled_unit_is_left_alone() {
        let fake = Fake::new(&unit("loaded", "active", "enabled", "no"));
        let outcome = run_with(
            &args(Some(State::Started), Some(true)),
            false,
            &fake.program().each_ref().map(String::as_str),
        )
        .unwrap();
        assert!(!outcome.changed);
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn daemon_reload_alone_always_reloads_and_with_a_unit_only_when_needed() {
        let fake = Fake::new(&unit("loaded", "active", "enabled", "no"));
        let program = fake.program();
        let program = program.each_ref().map(String::as_str);
        let alone = Args {
            name: None,
            daemon_reload: true,
            ..args(None, None)
        };
        let outcome = run_with(&alone, false, &program).unwrap();
        assert!(outcome.changed);
        assert_eq!(fake.calls(), ["daemon-reload"]);
        let with_unit = Args {
            daemon_reload: true,
            ..args(Some(State::Started), None)
        };
        let outcome = run_with(&with_unit, false, &program).unwrap();
        assert!(!outcome.changed);
        assert_eq!(fake.calls(), ["daemon-reload"]);
    }

    #[test]
    fn a_new_drop_in_reloads_systemd_first() {
        let fake = Fake::new(&format!(
            "Id=otelcol.service\nDropInPaths=\n{}",
            unit("loaded", "active", "enabled", "no")
        ));
        let dirs = tempfile::tempdir().unwrap();
        let program = fake.program();
        let program = program.each_ref().map(String::as_str);
        let roots = [dirs.path().to_path_buf()];
        let unchanged =
            super::run_in(&args(Some(State::Started), None), false, &program, &roots).unwrap();
        assert!(!unchanged.changed);
        std::fs::create_dir(dirs.path().join("otelcol.service.d")).unwrap();
        std::fs::write(
            dirs.path().join("otelcol.service.d/10-root.conf"),
            "[Service]\nUser=root\n",
        )
        .unwrap();
        let reloaded =
            super::run_in(&args(Some(State::Started), None), false, &program, &roots).unwrap();
        assert_eq!(
            reloaded.changes,
            ["reload systemd's unit files because `nginx` changed"]
        );
        assert_eq!(fake.calls(), ["daemon-reload"]);
    }

    #[test]
    fn a_changed_unit_file_reloads_systemd_first() {
        let fake = Fake::new(&unit("loaded", "active", "enabled", "yes"));
        let outcome = run_with(
            &args(Some(State::Restarted), None),
            false,
            &fake.program().each_ref().map(String::as_str),
        )
        .unwrap();
        assert_eq!(
            fake.calls(),
            ["daemon-reload", "restart --no-ask-password -- nginx"]
        );
        assert_eq!(
            outcome.changes[0],
            "reload systemd's unit files because `nginx` changed"
        );
    }

    #[test]
    fn check_mode_reports_without_calling() {
        let fake = Fake::new(&unit("loaded", "active", "enabled", "no"));
        let outcome = run_with(
            &args(Some(State::Stopped), Some(false)),
            true,
            &fake.program().each_ref().map(String::as_str),
        )
        .unwrap();
        assert_eq!(outcome.changes, ["disable `nginx`", "stop `nginx`"]);
        assert!(fake.calls().is_empty());
        let missing = Fake::new(&unit("not-found", "inactive", "", "no"));
        let outcome = run_with(
            &args(Some(State::Started), None),
            true,
            &missing.program().each_ref().map(String::as_str),
        )
        .unwrap();
        assert_eq!(
            outcome.skipped,
            Some(ember_protocol::Skip::Unknown(
                ember_protocol::Text::new()
                    .plain("the unit ")
                    .name("nginx")
                    .plain(" does not exist yet")
            ))
        );
        let error = run_with(
            &args(Some(State::Started), None),
            false,
            &missing.program().each_ref().map(String::as_str),
        )
        .unwrap_err();
        assert_eq!(error, "unit `nginx` does not exist");
    }

    #[test]
    fn static_units_count_as_enabled_and_reload_starts_a_stopped_unit() {
        let fake = Fake::new(&unit("loaded", "inactive", "static", "no"));
        let outcome = run_with(
            &args(Some(State::Reloaded), Some(true)),
            false,
            &fake.program().each_ref().map(String::as_str),
        )
        .unwrap();
        assert_eq!(fake.calls(), ["start --no-ask-password -- nginx"]);
        assert!(outcome.changed);
    }

    #[test]
    fn failures_name_the_command_and_suggest_become() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("systemctl");
        std::fs::write(
            &program,
            "#!/bin/sh\ncase \"$1\" in show) printf 'LoadState=loaded\\nActiveState=inactive\\nUnitFileState=enabled\\n';; *) echo 'Access denied' >&2; exit 1;; esac\n",
        )
        .unwrap();
        let shown = program.display().to_string();
        let error =
            run_with(&args(Some(State::Started), None), false, &["sh", &shown]).unwrap_err();
        assert_eq!(
            error,
            "`systemctl start nginx` failed: Access denied (run the task with `become: true`)"
        );
    }
}
