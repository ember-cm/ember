use ember_module::{Error, Outcome, Package, Problem, Result, Value, from_value};
use packaging::{Action, Failure, Job, Manager, Step, command, failure, pairs, version};

const AS_ROOT: &[&str] = &["unless you are root"];

fn installed(names: &[&str]) -> Result<Vec<(String, String)>> {
    let mut argv = vec!["pacman", "-Q", "--"];
    argv.extend(names);
    let ran = ember_module::run(&argv, None)?;
    Ok(pairs(&String::from_utf8_lossy(&ran.stdout))
        .into_iter()
        .filter(|(name, _)| names.contains(&name.as_str()))
        .collect())
}

fn line<'a>(operation: &'a str, flags: &[&'a str], names: &'a [String]) -> Vec<&'a str> {
    let mut argv = vec!["pacman", operation];
    argv.extend(flags);
    if !names.is_empty() {
        argv.push("--");
        argv.extend(names.iter().map(String::as_str));
    }
    argv
}

fn words<'a>(job: &Job<'a>) -> (&'static str, &'static [&'static str], &'a [String]) {
    match job {
        Job::Install(names) | Job::Latest(names) => ("-S", &["--needed"], names),
        Job::Remove(names) => ("-R", &[], names),
        Job::Everything => ("-Su", &[], &[]),
    }
}

fn steps(listed: &[(String, String)], old: &[(String, String)], remove: bool) -> Vec<Step> {
    listed
        .iter()
        .map(|(name, new)| match (remove, version(old, name)) {
            (true, _) => Step::new(Action::Remove, name, Some(new.clone())),
            (false, Some(old)) => Step::new(Action::Upgrade, name, Some(format!("{old} -> {new}"))),
            (false, None) => Step::new(Action::Install, name, Some(new.clone())),
        })
        .collect()
}

struct Pacman;

impl Manager for Pacman {
    fn installed(names: &[String]) -> Result<Vec<String>> {
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        Ok(installed(&names)?
            .into_iter()
            .map(|(name, _)| name)
            .collect())
    }

    fn refresh() -> Result<()> {
        command(&["pacman", "-Sy", "--noconfirm"], AS_ROOT).map(drop)
    }

    fn plan(job: &Job<'_>) -> std::result::Result<Vec<Step>, Failure> {
        let (operation, flags, names) = words(job);
        let mut all = vec!["--print", "--print-format", "%n %v"];
        all.extend(flags);
        let argv = line(operation, &all, names);
        let ran = ember_module::run(&argv, None)?;
        let stdout = String::from_utf8_lossy(&ran.stdout);
        if ran.code != 0 {
            let stderr = String::from_utf8_lossy(&ran.stderr);
            let message = failure(&argv, ran.code, &stderr, &stdout, AS_ROOT);
            if stderr.contains("target not found") {
                return Err(Failure::Missing(message));
            }
            return Err(Failure::Error(Error::failed(message)));
        }
        let listed = pairs(&stdout);
        let remove = matches!(job, Job::Remove(_));
        let old = if remove || listed.is_empty() {
            Vec::new()
        } else {
            let names: Vec<&str> = listed.iter().map(|(name, _)| name.as_str()).collect();
            installed(&names)?
        };
        Ok(steps(&listed, &old, remove))
    }

    fn apply(job: &Job<'_>, _steps: &[Step]) -> Result<()> {
        let (operation, flags, names) = words(job);
        let mut all = vec!["--noconfirm"];
        all.extend(flags);
        command(&line(operation, &all, names), AS_ROOT).map(drop)
    }
}

impl Package for Pacman {
    fn validate(_module: &str, args: &Value) -> Vec<Problem> {
        let mut problems = packaging::validate("pacman.package", args);
        let set = |key: &str| args.get(key) == Some(&Value::Bool(true));
        if set("update_cache") && !set("upgrade") {
            problems.push(
                Problem::new(
                    "update_cache",
                    "`update_cache` without `upgrade` would leave the host partly upgraded",
                )
                .hint("Arch supports only full upgrades; set `upgrade: true` as well"),
            );
        }
        problems
    }

    fn run(module: &str, args: &Value, check: bool) -> Result<Outcome> {
        match module {
            "package" => packaging::apply::<Self>(&from_value(args)?, check),
            other => Err(Error::failed(format!(
                "the pacman package has no module `{other}`"
            ))),
        }
    }
}

ember_module::package!(Pacman);

#[cfg(test)]
mod tests {
    use packaging::{Action, Step};

    use super::steps;

    #[test]
    fn listed_packages_are_installs_or_upgrades() {
        let pair = |name: &str, version: &str| (name.to_owned(), version.to_owned());
        let listed = [pair("ember-probe", "2.0-1"), pair("ember-extra", "1.0-1")];
        let old = [pair("ember-probe", "1.0-1")];
        let detail = |text: &str| Some(text.to_owned());
        assert_eq!(
            steps(&listed, &old, false),
            [
                Step::new(Action::Upgrade, "ember-probe", detail("1.0-1 -> 2.0-1")),
                Step::new(Action::Install, "ember-extra", detail("1.0-1")),
            ]
        );
        assert_eq!(
            steps(&listed[..1], &[], true),
            [Step::new(Action::Remove, "ember-probe", detail("2.0-1"))]
        );
    }
}
