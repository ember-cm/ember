mod check;
mod events;

use ember_module::{Error, Outcome, Output, Package, Result, Text, Value, from_value, read, run};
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

#[derive(Deserialize)]
struct Args {
    project_src: String,
    state: State,
    services: Option<Vec<String>>,
    pull: Pull,
    remove_orphans: bool,
}

impl Args {
    fn wants(&self, service: &str) -> bool {
        self.services
            .as_ref()
            .is_none_or(|services| services.iter().any(|wanted| wanted == service))
    }
}

fn command(args: &Args) -> Vec<String> {
    let mut argv: Vec<String> = ["docker", "compose", "--project-directory"]
        .map(str::to_owned)
        .to_vec();
    argv.push(args.project_src.clone());
    let action = match args.state {
        State::Present => "up",
        State::Absent => "down",
        State::Stopped => "stop",
        State::Restarted => "restart",
    };
    argv.push(action.to_owned());
    if args.state == State::Present {
        argv.extend(["--detach", "--no-color"].map(str::to_owned));
        let pull = match args.pull {
            Pull::Always => Some("always"),
            Pull::Missing => Some("missing"),
            Pull::Never => Some("never"),
            Pull::Policy => None,
        };
        if let Some(pull) = pull {
            argv.extend(["--pull".to_owned(), pull.to_owned()]);
        }
    }
    if args.remove_orphans && matches!(args.state, State::Present | State::Absent) {
        argv.push("--remove-orphans".to_owned());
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

fn compose_file_known(project: &str) -> Result<()> {
    read(&format!("{project}/.env"))?;
    for name in COMPOSE_FILES {
        if read(&format!("{project}/{name}"))?.is_some() {
            return Ok(());
        }
    }
    Err(Error::unknown(format!(
        "`{project}` has no compose file yet"
    )))
}

struct Docker;

impl Package for Docker {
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
        let mut outcome = Outcome::unchanged();
        for event in events::read(&String::from_utf8_lossy(&ran.stderr)) {
            outcome = outcome.change(
                event.effect,
                event.verb,
                Text::new().plain(event.kind).plain(" ").name(event.name),
            );
        }
        Ok(outcome)
    }
}

ember_module::package!(Docker);

#[cfg(test)]
mod tests {
    use super::{Args, Pull, State, command};

    fn args(state: State) -> Args {
        Args {
            project_src: "/srv/app".to_owned(),
            state,
            services: None,
            pull: Pull::Policy,
            remove_orphans: true,
        }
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
