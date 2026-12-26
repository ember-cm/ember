use ember_module::{Error, Outcome, Package, Problem, Result, Value, from_value};
use packaging::{Action, Failure, Job, Manager, Step, command, names, pairs, version};

const FORMAT: &str = "%{name} %{version}-%{release}\n";
const AS_ROOT: &[&str] = &["superuser", "Permission denied"];

fn installed(names: &[&str]) -> Result<Vec<(String, String)>> {
    let mut argv = vec!["rpm", "-q", "--qf", FORMAT, "--"];
    argv.extend(names);
    let ran = ember_module::run(&argv, None)?;
    let found = pairs(&String::from_utf8_lossy(&ran.stdout));
    Ok(found
        .into_iter()
        .filter(|(name, _)| names.contains(&name.as_str()))
        .collect())
}

fn query(names: &[&str], upgrades: bool) -> Result<Vec<(String, String)>> {
    let mut argv = vec!["dnf", "repoquery", "-q", "--latest-limit=1", "--qf", FORMAT];
    if upgrades {
        argv.push("--upgrades");
    }
    if !names.is_empty() {
        argv.push("--");
        argv.extend(names);
    }
    Ok(pairs(&command(&argv, AS_ROOT)?))
}

fn upgrades(names: &[&str]) -> Result<Vec<Step>> {
    let newer = query(names, true)?;
    let listed: Vec<&str> = newer.iter().map(|(name, _)| name.as_str()).collect();
    let old = if listed.is_empty() {
        Vec::new()
    } else {
        installed(&listed)?
    };
    Ok(newer
        .iter()
        .map(|(name, new)| {
            let detail = match version(&old, name) {
                Some(old) => format!("{old} -> {new}"),
                None => new.clone(),
            };
            Step::new(Action::Upgrade, name, Some(detail))
        })
        .collect())
}

fn installs(names: &[&str]) -> std::result::Result<Vec<Step>, Failure> {
    let available = query(names, false)?;
    names
        .iter()
        .map(|name| match version(&available, name) {
            Some(new) => Ok(Step::new(Action::Install, name, Some(new.to_owned()))),
            None => Err(Failure::Missing(format!(
                "dnf finds no package `{name}` in the enabled repositories"
            ))),
        })
        .collect()
}

fn run(verb: &str, names: &[&str]) -> Result<()> {
    let mut argv = vec!["dnf", verb, "-y", "-q"];
    if !names.is_empty() {
        argv.push("--");
        argv.extend(names);
    }
    command(&argv, AS_ROOT).map(drop)
}

fn strs(names: &[String]) -> Vec<&str> {
    names.iter().map(String::as_str).collect()
}

struct Dnf;

impl Manager for Dnf {
    fn installed(names: &[String]) -> Result<Vec<String>> {
        Ok(installed(&strs(names))?
            .into_iter()
            .map(|(name, _)| name)
            .collect())
    }

    fn refresh() -> Result<()> {
        command(&["dnf", "makecache", "-q"], AS_ROOT).map(drop)
    }

    fn plan(job: &Job<'_>) -> std::result::Result<Vec<Step>, Failure> {
        match job {
            Job::Install(names) => installs(&strs(names)),
            Job::Latest(names) => {
                let names = strs(names);
                let found = installed(&names)?;
                let missing: Vec<&str> = names
                    .iter()
                    .copied()
                    .filter(|name| version(&found, name).is_none())
                    .collect();
                let present: Vec<&str> = names
                    .iter()
                    .copied()
                    .filter(|name| version(&found, name).is_some())
                    .collect();
                let mut steps = if missing.is_empty() {
                    Vec::new()
                } else {
                    installs(&missing)?
                };
                if !present.is_empty() {
                    steps.extend(upgrades(&present)?);
                }
                Ok(steps)
            }
            Job::Remove(names) => {
                let found = installed(&strs(names))?;
                Ok(found
                    .into_iter()
                    .map(|(name, old)| Step::new(Action::Remove, &name, Some(old)))
                    .collect())
            }
            Job::Everything => Ok(upgrades(&[])?),
        }
    }

    fn apply(job: &Job<'_>, steps: &[Step]) -> Result<()> {
        match job {
            Job::Install(_) | Job::Latest(_) => {
                let installs = names(steps, Action::Install);
                if !installs.is_empty() {
                    run("install", &installs)?;
                }
                let upgrades = names(steps, Action::Upgrade);
                if !upgrades.is_empty() {
                    run("upgrade", &upgrades)?;
                }
                Ok(())
            }
            Job::Remove(_) => run("remove", &names(steps, Action::Remove)),
            Job::Everything => run("upgrade", &[]),
        }
    }
}

impl Package for Dnf {
    fn validate(_module: &str, args: &Value) -> Vec<Problem> {
        packaging::validate("dnf.package", args)
    }

    fn run(module: &str, args: &Value, check: bool) -> Result<Outcome> {
        match module {
            "package" => packaging::apply::<Self>(&from_value(args)?, check),
            other => Err(Error::failed(format!(
                "the dnf package has no module `{other}`"
            ))),
        }
    }
}

ember_module::package!(Dnf);
