//! What the packages for system package managers share: their arguments,
//! the order of their work and how they report it.

use ember_module::{Effect, Error, Outcome, Problem, Result, Text, Value};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Present,
    Latest,
    Absent,
}

#[derive(Debug, Deserialize)]
pub struct Args {
    pub name: Option<Vec<String>>,
    pub state: State,
    pub update_cache: bool,
    pub upgrade: bool,
}

pub enum Job<'a> {
    Install(&'a [String]),
    Latest(&'a [String]),
    Remove(&'a [String]),
    Everything,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Install,
    Upgrade,
    Downgrade,
    Remove,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub action: Action,
    pub name: String,
    pub detail: Option<String>,
}

impl Step {
    pub fn new(action: Action, name: &str, detail: Option<String>) -> Self {
        Self {
            action,
            name: name.to_owned(),
            detail,
        }
    }
}

pub enum Failure {
    Missing(String),
    Error(Error),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

pub trait Manager {
    fn installed(names: &[String]) -> Result<Vec<String>>;
    fn refresh() -> Result<()>;
    fn plan(job: &Job<'_>) -> std::result::Result<Vec<Step>, Failure>;
    fn apply(job: &Job<'_>, steps: &[Step]) -> Result<()>;
}

pub fn apply<M: Manager>(args: &Args, check: bool) -> Result<Outcome> {
    if args.update_cache && !check {
        M::refresh()?;
    }
    let names = args.name.as_deref().unwrap_or_default();
    let found = if names.is_empty() {
        Vec::new()
    } else {
        M::installed(names)?
    };
    let chosen: Vec<String> = names
        .iter()
        .filter(|name| found.contains(name) == (args.state == State::Absent))
        .cloned()
        .collect();
    let mut jobs = Vec::new();
    if args.upgrade {
        jobs.push(Job::Everything);
    }
    match args.state {
        State::Absent if !chosen.is_empty() => jobs.push(Job::Remove(&chosen)),
        State::Present if !chosen.is_empty() => jobs.push(Job::Install(&chosen)),
        State::Latest if !names.is_empty() => jobs.push(Job::Latest(names)),
        _ => {}
    }
    let mut outcome = Outcome::unchanged();
    for job in &jobs {
        let steps = match M::plan(job) {
            Ok(steps) => steps,
            Err(Failure::Missing(_)) if check && args.update_cache => {
                return Ok(Outcome::unknown(Text::new().plain(
                    "the package lists would be updated first, so the packages cannot be checked",
                )));
            }
            Err(Failure::Missing(message)) => return Err(Error::failed(message)),
            Err(Failure::Error(error)) => return Err(error),
        };
        if steps.is_empty() {
            continue;
        }
        if !check {
            M::apply(job, &steps)?;
        }
        for step in steps {
            outcome = report(outcome, step);
        }
    }
    Ok(outcome)
}

fn report(outcome: Outcome, step: Step) -> Outcome {
    let (effect, verb) = match step.action {
        Action::Install => (Effect::Add, "install"),
        Action::Upgrade => (Effect::Update, "upgrade"),
        Action::Downgrade => (Effect::Update, "downgrade"),
        Action::Remove => (Effect::Remove, "remove"),
    };
    let text = Text::new().name(&step.name);
    let text = match step.detail {
        Some(detail) => text.detail(detail),
        None => text,
    };
    outcome.change(effect, verb, text)
}

pub fn names(steps: &[Step], action: Action) -> Vec<&str> {
    steps
        .iter()
        .filter(|step| step.action == action)
        .map(|step| step.name.as_str())
        .collect()
}

pub fn pairs(text: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        if let (Some(name), Some(version), None) = (words.next(), words.next(), words.next())
            && !found.iter().any(|(known, _)| known == name)
        {
            found.push((name.to_owned(), version.to_owned()));
        }
    }
    found
}

pub fn version<'a>(found: &'a [(String, String)], name: &str) -> Option<&'a str> {
    found
        .iter()
        .find(|(known, _)| known == name)
        .map(|(_, version)| version.as_str())
}

pub fn command(argv: &[&str], as_root: &[&str]) -> Result<String> {
    let ran = ember_module::run(argv, None)?;
    let stdout = String::from_utf8_lossy(&ran.stdout).into_owned();
    if ran.code == 0 {
        return Ok(stdout);
    }
    let stderr = String::from_utf8_lossy(&ran.stderr);
    Err(Error::failed(failure(
        argv, ran.code, &stderr, &stdout, as_root,
    )))
}

pub fn failure(argv: &[&str], code: i32, stderr: &str, stdout: &str, as_root: &[&str]) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(6)
        .collect();
    let mut message = format!(
        "`{}` failed with exit code {code}: {}",
        argv.join(" "),
        lines.join("; ")
    );
    if as_root.iter().any(|text| stderr.contains(text)) {
        message.push_str(" (run the task with `become: true`)");
    }
    message
}

pub fn plain(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+-@".contains(c))
}

pub fn validate(module: &str, args: &Value) -> Vec<Problem> {
    let mut problems = Vec::new();
    let names: Vec<&str> = match args.get("name") {
        Some(Value::List(items)) => items.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    for name in names.iter().filter(|name| !plain(name)) {
        problems.push(
            Problem::new("name", format!("`{name}` is not a package name"))
                .hint("give plain names such as `nginx`; list several as a YAML list"),
        );
    }
    let set = |key: &str| args.get(key) == Some(&Value::Bool(true));
    if names.is_empty() && !set("update_cache") && !set("upgrade") {
        problems.push(Problem::new(
            "name",
            format!("`{module}` needs `name`, `update_cache` or `upgrade`"),
        ));
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::{failure, pairs, plain};

    #[test]
    fn listed_lines_become_names_and_versions() {
        let text = "ember-extra 1.0-1\n\nember-probe 2.0-1\nember-probe 2.0-1\npackage ember-gone is not installed\n";
        assert_eq!(
            pairs(text),
            [
                ("ember-extra".to_owned(), "1.0-1".to_owned()),
                ("ember-probe".to_owned(), "2.0-1".to_owned())
            ]
        );
    }

    #[test]
    fn names_are_plain() {
        assert!(plain("python3.12-devel"));
        assert!(plain("gcc-c++"));
        assert!(plain("lib32-glibc"));
        assert!(!plain("-y"));
        assert!(!plain("nginx curl"));
        assert!(!plain("@development"));
        assert!(!plain("/usr/bin/vim"));
    }

    #[test]
    fn failures_quote_the_tool_and_ask_for_root_when_it_does() {
        assert_eq!(
            failure(
                &["pacman", "-S", "x"],
                1,
                "error: you cannot perform this operation unless you are root.\n",
                "",
                &["unless you are root"]
            ),
            "`pacman -S x` failed with exit code 1: error: you cannot perform this operation unless you are root. (run the task with `become: true`)"
        );
    }
}
