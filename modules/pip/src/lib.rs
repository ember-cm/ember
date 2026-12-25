use ember_module::{
    Effect, Error, Outcome, Package, Problem, Result, Text, Value, from_value, run, stat,
};
use serde::Deserialize;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum State {
    Present,
    Latest,
    Absent,
}

#[derive(Deserialize)]
struct Packages {
    name: Option<Vec<String>>,
    requirements: Option<String>,
    state: State,
    python: String,
    break_system_packages: bool,
}

#[derive(Deserialize)]
struct Virtualenv {
    path: String,
    python: String,
    system_site_packages: bool,
}

#[derive(Deserialize)]
struct Report {
    install: Vec<Planned>,
}

#[derive(Deserialize)]
struct Planned {
    metadata: Metadata,
}

#[derive(Deserialize)]
struct Metadata {
    name: String,
    version: String,
}

#[derive(Deserialize)]
struct Listed {
    name: String,
}

fn normalized(name: &str) -> String {
    name.to_lowercase().replace(['_', '.'], "-")
}

fn pip(argv: &[String]) -> Result<String> {
    let words: Vec<&str> = argv.iter().map(String::as_str).collect();
    let ran = run(&words, None)?;
    if ran.code == 0 {
        return Ok(String::from_utf8_lossy(&ran.stdout).into_owned());
    }
    let stderr = String::from_utf8_lossy(&ran.stderr);
    if stderr.contains("externally-managed-environment") {
        return Err(Error::failed(format!(
            "`{}` refuses to install into a Python that the system's package manager owns; \
             make a virtualenv with `pip.virtualenv` and pass its `bin/python`, or set `break_system_packages: true`",
            argv.first().map_or("python3", String::as_str)
        )));
    }
    let reason = stderr
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();
    Err(Error::failed(format!(
        "`{}` failed with exit code {}: {}",
        argv.join(" "),
        ran.code,
        reason.trim()
    )))
}

fn install_argv(args: &Packages, dry_run: bool) -> Vec<String> {
    let mut argv: Vec<String> = [args.python.as_str(), "-m", "pip", "install"]
        .map(str::to_owned)
        .to_vec();
    if dry_run {
        argv.extend(["--dry-run", "--quiet", "--report", "-"].map(str::to_owned));
    }
    argv.extend(["--disable-pip-version-check", "--no-input"].map(str::to_owned));
    if args.state == State::Latest {
        argv.push("--upgrade".to_owned());
    }
    if args.break_system_packages {
        argv.push("--break-system-packages".to_owned());
    }
    if let Some(file) = &args.requirements {
        argv.extend(["--requirement".to_owned(), file.clone()]);
    }
    argv.extend(args.name.iter().flatten().cloned());
    argv
}

fn planned(report: &str) -> Result<Vec<Metadata>> {
    let report: Report = serde_json::from_str(report)
        .map_err(|error| Error::failed(format!("pip's report could not be read: {error}")))?;
    Ok(report
        .install
        .into_iter()
        .map(|item| item.metadata)
        .collect())
}

fn install(args: &Packages, check: bool) -> Result<Outcome> {
    let report = pip(&install_argv(args, true))?;
    let mut outcome = Outcome::unchanged();
    let found = planned(&report)?;
    if found.is_empty() {
        return Ok(outcome);
    }
    for item in &found {
        outcome = outcome.change(
            Effect::Add,
            "install",
            Text::new()
                .name(&item.name)
                .plain(format!(" {}", item.version)),
        );
    }
    if !check {
        pip(&install_argv(args, false))?;
    }
    Ok(outcome)
}

fn remove(args: &Packages, check: bool) -> Result<Outcome> {
    let base = [args.python.as_str(), "-m", "pip"].map(str::to_owned);
    let mut list = base.to_vec();
    list.extend(["list", "--format=json", "--disable-pip-version-check"].map(str::to_owned));
    let listed: Vec<Listed> = serde_json::from_str(&pip(&list)?)
        .map_err(|error| Error::failed(format!("pip's list could not be read: {error}")))?;
    let installed: Vec<String> = listed.iter().map(|item| normalized(&item.name)).collect();
    let gone: Vec<&String> = args
        .name
        .iter()
        .flatten()
        .filter(|name| installed.contains(&normalized(name)))
        .collect();
    let mut outcome = Outcome::unchanged();
    if gone.is_empty() {
        return Ok(outcome);
    }
    for name in &gone {
        outcome = outcome.change(Effect::Remove, "remove", Text::new().name(*name));
    }
    if !check {
        let mut argv = base.to_vec();
        argv.extend(["uninstall", "--yes", "--disable-pip-version-check"].map(str::to_owned));
        if args.break_system_packages {
            argv.push("--break-system-packages".to_owned());
        }
        argv.extend(gone.into_iter().cloned());
        pip(&argv)?;
    }
    Ok(outcome)
}

fn virtualenv(args: &Virtualenv, check: bool) -> Result<Outcome> {
    let python = format!("{}/bin/python", args.path.trim_end_matches('/'));
    let outcome = Outcome::unchanged().with("python", python.as_str());
    if stat(&python)?.is_some() {
        return Ok(outcome);
    }
    if !check {
        let mut argv = vec![args.python.as_str(), "-m", "venv", args.path.as_str()];
        if args.system_site_packages {
            argv.push("--system-site-packages");
        }
        let ran = run(&argv, None)?;
        if ran.code != 0 {
            let output = String::from_utf8_lossy(&ran.stdout);
            let hint = if output.contains("ensurepip") {
                "; install the system's venv package, such as python3-venv"
            } else {
                ""
            };
            return Err(Error::failed(format!(
                "`{}` failed with exit code {}{hint}",
                argv.join(" "),
                ran.code
            )));
        }
    }
    Ok(outcome.change(
        Effect::Add,
        "create",
        Text::new().plain("the virtualenv ").path(&args.path),
    ))
}

struct Pip;

impl Package for Pip {
    fn validate(module: &str, args: &Value) -> Vec<Problem> {
        let mut problems = Vec::new();
        if module == "virtualenv" {
            return problems;
        }
        let named = args.get("name").is_some_and(|value| *value != Value::Null);
        let file = args
            .get("requirements")
            .is_some_and(|value| *value != Value::Null);
        let absent = args.get("state").and_then(Value::as_str) == Some("absent");
        match (named, file) {
            (false, false) => problems.push(Problem::new(
                "name",
                "`pip.package` needs `name` or `requirements`",
            )),
            (true, true) => problems.push(Problem::new(
                "requirements",
                "`pip.package` takes `name` or `requirements`, not both",
            )),
            (false, true) if absent => problems.push(Problem::new(
                "requirements",
                "`absent` removes packages by `name`, not from a requirements file",
            )),
            _ => {}
        }
        if absent && let Some(Value::List(names)) = args.get("name") {
            for name in names.iter().filter_map(Value::as_str) {
                if !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
                {
                    problems.push(Problem::new(
                        "name",
                        format!("`absent` takes plain names, not `{name}`"),
                    ));
                }
            }
        }
        problems
    }

    fn run(module: &str, args: &Value, check: bool) -> Result<Outcome> {
        match module {
            "package" => {
                let args: Packages = from_value(args)?;
                match args.state {
                    State::Absent => remove(&args, check),
                    State::Present | State::Latest => install(&args, check),
                }
            }
            "virtualenv" => virtualenv(&from_value(args)?, check),
            other => Err(Error::failed(format!(
                "the pip package has no module `{other}`"
            ))),
        }
    }
}

ember_module::package!(Pip);

#[cfg(test)]
mod tests {
    use super::{Packages, State, install_argv, normalized, planned};

    #[test]
    fn installs_ask_pip_first() {
        let args = Packages {
            name: Some(vec!["requests".to_owned(), "django>=5,<6".to_owned()]),
            requirements: None,
            state: State::Latest,
            python: "/srv/app/venv/bin/python".to_owned(),
            break_system_packages: false,
        };
        assert_eq!(
            install_argv(&args, true).join(" "),
            "/srv/app/venv/bin/python -m pip install --dry-run --quiet --report - --disable-pip-version-check --no-input --upgrade requests django>=5,<6"
        );
        assert_eq!(
            install_argv(&args, false).join(" "),
            "/srv/app/venv/bin/python -m pip install --disable-pip-version-check --no-input --upgrade requests django>=5,<6"
        );
    }

    #[test]
    fn reports_name_what_would_be_installed() {
        let report = r#"{"version": "1", "install": [{"metadata": {"name": "requests", "version": "2.32.3"}, "requested": true}]}"#;
        let found = planned(report).unwrap_or_default();
        let names: Vec<String> = found
            .iter()
            .map(|item| format!("{} {}", item.name, item.version))
            .collect();
        assert_eq!(names, ["requests 2.32.3"]);
        assert!(planned(r#"{"install": []}"#).is_ok_and(|found| found.is_empty()));
        assert_eq!(normalized("Zope.Interface_x"), "zope-interface-x");
    }
}
