mod check;
mod events;

use ember_module::{
    Effect, Error, Outcome, Output, Package, Problem, Result, Text, Value, from_value, read, run,
};
use serde::Deserialize;

const COMPOSE_FILES: [&str; 4] = [
    "compose.yaml",
    "compose.yml",
    "docker-compose.yaml",
    "docker-compose.yml",
];
const SHOWN_ERROR_LINES: usize = 5;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum State {
    Present,
    Absent,
    Stopped,
    Restarted,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Pull {
    Always,
    Missing,
    Never,
    Policy,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Recreate {
    Auto,
    Always,
    Never,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Build {
    Policy,
    Always,
    Never,
}

#[derive(Deserialize)]
struct Args {
    project_src: String,
    state: State,
    services: Option<Vec<String>>,
    pull: Pull,
    build: Build,
    recreate: Recreate,
    remove_orphans: bool,
    wait: bool,
    wait_timeout: Option<u32>,
    timeout: Option<u32>,
}

#[derive(Default)]
struct Actions(Vec<(Effect, &'static str, String, String)>);

impl Actions {
    fn add(&mut self, effect: Effect, verb: &'static str, kind: &str, name: &str) {
        self.0
            .push((effect, verb, kind.to_owned(), name.to_owned()));
    }

    fn outcome(self) -> Outcome {
        let mut outcome = Outcome::unchanged();
        let mut actions = Vec::new();
        for (effect, verb, kind, name) in self.0 {
            outcome = outcome.change(
                effect,
                verb,
                Text::new().plain(&kind).plain(" ").name(&name),
            );
            actions.push(Value::map([
                ("action", verb),
                ("kind", &kind),
                ("name", &name),
            ]));
        }
        outcome.with("actions", Value::List(actions))
    }
}

impl Args {
    fn wants(&self, service: &str) -> bool {
        self.services
            .as_ref()
            .is_none_or(|services| services.iter().any(|wanted| wanted == service))
    }
}

fn command(args: &Args) -> Vec<String> {
    let action = match args.state {
        State::Present => "up",
        State::Absent => "down",
        State::Stopped => "stop",
        State::Restarted => "restart",
    };
    let mut argv = vec![
        "docker",
        "compose",
        "--project-directory",
        &args.project_src,
        action,
    ];
    if args.state == State::Present {
        argv.extend(["--detach", "--no-color"]);
        argv.extend(match args.pull {
            Pull::Always => ["--pull", "always"].as_slice(),
            Pull::Missing => &["--pull", "missing"],
            Pull::Never => &["--pull", "never"],
            Pull::Policy => &[],
        });
        argv.extend(match args.build {
            Build::Always => Some("--build"),
            Build::Never => Some("--no-build"),
            Build::Policy => None,
        });
        argv.extend(match args.recreate {
            Recreate::Always => Some("--force-recreate"),
            Recreate::Never => Some("--no-recreate"),
            Recreate::Auto => None,
        });
        argv.extend(args.wait.then_some("--wait"));
    }
    if args.remove_orphans && matches!(args.state, State::Present | State::Absent) {
        argv.push("--remove-orphans");
    }
    let mut argv: Vec<String> = argv.into_iter().map(str::to_owned).collect();
    if let Some(seconds) = args
        .wait_timeout
        .filter(|_| args.wait && args.state == State::Present)
    {
        argv.extend(["--wait-timeout".to_owned(), seconds.to_string()]);
    }
    if let Some(seconds) = args.timeout {
        argv.extend(["--timeout".to_owned(), seconds.to_string()]);
    }
    argv.extend(args.services.iter().flatten().cloned());
    argv
}

fn docker(argv: &[&str]) -> Result<Output> {
    let ran = run(argv, None)?;
    if ran.code == 0 {
        return Ok(ran);
    }
    let stderr = String::from_utf8_lossy(&ran.stderr);
    let lines: Vec<&str> = stderr
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let shown = lines
        .get(lines.len().saturating_sub(SHOWN_ERROR_LINES)..)
        .unwrap_or_default();
    Err(Error::failed(format!(
        "`{}` failed with exit code {}: {}",
        argv.iter().take(3).copied().collect::<Vec<_>>().join(" "),
        ran.code,
        shown.join("\n")
    )))
}

fn setting(env: &str, key: &str) -> Option<String> {
    env.lines()
        .rev()
        .filter_map(|line| {
            line.trim()
                .strip_prefix(key)?
                .trim_start()
                .strip_prefix('=')
        })
        .next()
        .map(|value| value.trim().trim_matches(['"', '\'']).to_owned())
}

fn compose_file_known(project: &str) -> Result<()> {
    let env =
        read(&format!("{project}/.env"))?.map(|env| String::from_utf8_lossy(&env).into_owned());
    let listed = env.as_deref().and_then(|env| {
        let separator = setting(env, "COMPOSE_PATH_SEPARATOR").unwrap_or_else(|| ":".to_owned());
        let files = setting(env, "COMPOSE_FILE")?;
        Some(
            files
                .split(separator.as_str())
                .map(str::to_owned)
                .collect::<Vec<_>>(),
        )
    });
    let missing = || Error::unknown(format!("`{project}` has no compose file yet"));
    match listed {
        Some(files) => {
            for name in files.iter().filter(|name| !name.starts_with('/')) {
                read(&format!("{project}/{name}"))?.ok_or_else(missing)?;
            }
            Ok(())
        }
        None => {
            for name in COMPOSE_FILES {
                if read(&format!("{project}/{name}"))?.is_some() {
                    return Ok(());
                }
            }
            Err(missing())
        }
    }
}

struct Docker;

impl Package for Docker {
    fn validate(_module: &str, args: &Value) -> Vec<Problem> {
        let set = |key: &str| args.get(key).is_some_and(|value| *value != Value::Null);
        if set("wait_timeout") && args.get("wait") != Some(&Value::Bool(true)) {
            return vec![
                Problem::new("wait_timeout", "`wait_timeout` needs `wait: true`")
                    .hint("set `wait: true`, or leave `wait_timeout` out"),
            ];
        }
        Vec::new()
    }

    fn run(module: &str, args: &Value, check: bool) -> Result<Outcome> {
        if module != "compose" {
            return Err(Error::failed(format!(
                "the docker package has no module `{module}`"
            )));
        }
        let args: Args = from_value(args)?;
        if check {
            compose_file_known(&args.project_src)?;
            return check::plan(&args);
        }
        let argv = command(&args);
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        let ran = docker(&argv)?;
        let mut actions = Actions::default();
        for event in events::read(&String::from_utf8_lossy(&ran.stderr)) {
            actions.add(event.effect, event.verb, &event.kind, &event.name);
        }
        Ok(actions.outcome())
    }
}

ember_module::package!(Docker);

#[cfg(test)]
mod tests {
    use super::{Args, Build, Pull, Recreate, State, command, setting};

    fn args(state: State) -> Args {
        Args {
            project_src: "/srv/app".to_owned(),
            state,
            services: None,
            pull: Pull::Policy,
            build: Build::Policy,
            recreate: Recreate::Auto,
            remove_orphans: true,
            wait: false,
            wait_timeout: None,
            timeout: None,
        }
    }

    #[test]
    fn compose_settings_are_read_from_the_env_file() {
        let env = "# files\nCOMPOSE_FILE_EXTRA=no\nCOMPOSE_FILE = 'base.yml:more.yml'\nOTHER=1\n";
        assert_eq!(
            setting(env, "COMPOSE_FILE").as_deref(),
            Some("base.yml:more.yml")
        );
        assert_eq!(setting(env, "COMPOSE_PROFILES"), None);
    }

    #[test]
    fn commands_follow_the_arguments() {
        assert_eq!(
            command(&Args {
                pull: Pull::Missing,
                ..args(State::Present)
            })
            .join(" "),
            "docker compose --project-directory /srv/app up --detach --no-color --pull missing --remove-orphans"
        );
        assert_eq!(
            command(&Args {
                build: Build::Never,
                recreate: Recreate::Always,
                wait: true,
                wait_timeout: Some(60),
                timeout: Some(5),
                remove_orphans: false,
                ..args(State::Present)
            })
            .join(" "),
            "docker compose --project-directory /srv/app up --detach --no-color --no-build --force-recreate --wait --wait-timeout 60 --timeout 5"
        );
        assert_eq!(
            command(&Args {
                services: Some(vec!["web".to_owned()]),
                ..args(State::Restarted)
            })
            .join(" "),
            "docker compose --project-directory /srv/app restart web"
        );
        assert_eq!(
            command(&args(State::Absent)).join(" "),
            "docker compose --project-directory /srv/app down --remove-orphans"
        );
    }
}
