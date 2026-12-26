use ember_module::{Error, Outcome, Package, Problem, Result, Value, from_value};
use packaging::{Action, Failure, Job, Manager, Step, command, failure};

const AS_ROOT: &[&str] = &["Permission denied", "Unable to lock database"];

fn planned(text: &str) -> Vec<Step> {
    text.lines()
        .filter_map(|line| {
            let (_, rest) = line.trim().strip_prefix('(')?.split_once(") ")?;
            let (verb, rest) = rest.split_once(' ')?;
            let (name, detail) = rest.split_once(" (")?;
            let detail = detail.strip_suffix(')')?.to_owned();
            let action = match verb {
                "Installing" => Action::Install,
                "Upgrading" => Action::Upgrade,
                "Downgrading" => Action::Downgrade,
                "Purging" => Action::Remove,
                _ => return None,
            };
            Some(Step::new(action, name, Some(detail)))
        })
        .collect()
}

fn line<'a>(verb: &'a str, flag: &'a str, extra: &[&'a str], names: &'a [String]) -> Vec<&'a str> {
    let mut argv = vec!["apk", verb, flag];
    argv.extend(extra);
    if !names.is_empty() {
        argv.push("--");
        argv.extend(names.iter().map(String::as_str));
    }
    argv
}

fn words<'a>(job: &Job<'a>) -> (&'static str, &'static [&'static str], &'a [String]) {
    match job {
        Job::Install(names) => ("add", &[], names),
        Job::Latest(names) => ("add", &["--upgrade"], names),
        Job::Remove(names) => ("del", &[], names),
        Job::Everything => ("upgrade", &[], &[]),
    }
}

struct Apk;

impl Manager for Apk {
    fn installed(names: &[String]) -> Result<Vec<String>> {
        let mut argv = vec!["apk", "info", "-e", "--"];
        argv.extend(names.iter().map(String::as_str));
        let ran = ember_module::run(&argv, None)?;
        let text = String::from_utf8_lossy(&ran.stdout);
        Ok(text
            .lines()
            .map(str::trim)
            .filter(|line| names.iter().any(|name| name == line))
            .map(str::to_owned)
            .collect())
    }

    fn refresh() -> Result<()> {
        command(&["apk", "update", "-q"], AS_ROOT).map(drop)
    }

    fn plan(job: &Job<'_>) -> std::result::Result<Vec<Step>, Failure> {
        let (verb, extra, names) = words(job);
        let argv = line(verb, "-s", extra, names);
        let ran = ember_module::run(&argv, None)?;
        let stdout = String::from_utf8_lossy(&ran.stdout);
        if ran.code == 0 {
            return Ok(planned(&stdout));
        }
        let stderr = String::from_utf8_lossy(&ran.stderr);
        let message = failure(&argv, ran.code, &stderr, &stdout, AS_ROOT);
        if stderr.contains("no such package") {
            return Err(Failure::Missing(message));
        }
        Err(Failure::Error(Error::failed(message)))
    }

    fn apply(job: &Job<'_>, _steps: &[Step]) -> Result<()> {
        let (verb, extra, names) = words(job);
        command(&line(verb, "-q", extra, names), AS_ROOT).map(drop)
    }
}

impl Package for Apk {
    fn validate(_module: &str, args: &Value) -> Vec<Problem> {
        packaging::validate("apk.package", args)
    }

    fn run(module: &str, args: &Value, check: bool) -> Result<Outcome> {
        match module {
            "package" => packaging::apply::<Self>(&from_value(args)?, check),
            other => Err(Error::failed(format!(
                "the apk package has no module `{other}`"
            ))),
        }
    }
}

ember_module::package!(Apk);

#[cfg(test)]
mod tests {
    use packaging::{Action, Step};

    use super::planned;

    #[test]
    fn simulated_lines_become_steps() {
        let text = "(1/3) Installing ember-extra (1.0-r0)\n(2/3) Upgrading ember-probe (1.0-r0 -> 2.0-r0)\n(3/3) Purging old (0.9-r1)\nExecuting busybox-1.37.0-r30.trigger\nOK: 8220 KiB in 18 packages\n";
        let detail = |text: &str| Some(text.to_owned());
        assert_eq!(
            planned(text),
            [
                Step::new(Action::Install, "ember-extra", detail("1.0-r0")),
                Step::new(Action::Upgrade, "ember-probe", detail("1.0-r0 -> 2.0-r0")),
                Step::new(Action::Remove, "old", detail("0.9-r1")),
            ]
        );
    }
}
