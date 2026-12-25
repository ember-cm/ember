mod table;

use ember_module::{Effect, Error, Outcome, Package, Problem, Result, Text, Value, from_value};
use serde::Deserialize;

use table::{Edit, Table, lines, set_env, set_job};

const FIELDS: [&str; 5] = ["minute", "hour", "day", "month", "weekday"];

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum State {
    Present,
    Absent,
}

#[derive(Deserialize)]
struct Job {
    name: String,
    job: Option<String>,
    minute: Option<String>,
    hour: Option<String>,
    day: Option<String>,
    month: Option<String>,
    weekday: Option<String>,
    special_time: Option<String>,
    user: Option<String>,
    cron_file: Option<String>,
    disabled: bool,
    state: State,
}

#[derive(Deserialize)]
struct Env {
    name: String,
    value: Option<String>,
    user: Option<String>,
    cron_file: Option<String>,
    state: State,
}

fn job_line(job: &Job, in_file: bool) -> Option<String> {
    let command = job.job.as_deref()?;
    let schedule = match &job.special_time {
        Some(special) => format!("@{special}"),
        None => [&job.minute, &job.hour, &job.day, &job.month, &job.weekday]
            .iter()
            .map(|field| field.as_deref().unwrap_or("*"))
            .collect::<Vec<_>>()
            .join(" "),
    };
    let user = if in_file {
        format!(" {}", job.user.as_deref().unwrap_or("root"))
    } else {
        String::new()
    };
    let disabled = if job.disabled { "#" } else { "" };
    Some(format!("{disabled}{schedule}{user} {command}"))
}

fn text(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn one_line(args: &Value, key: &str, problems: &mut Vec<Problem>) {
    if text(args, key).is_some_and(|found| found.contains('\n')) {
        problems.push(Problem::new(key, format!("`{key}` must be one line")));
    }
}

fn check_common(args: &Value, problems: &mut Vec<Problem>) {
    if let Some(file) = text(args, "cron_file") {
        let valid = !file.is_empty()
            && file
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !valid {
            problems.push(
                Problem::new("cron_file", "`cron_file` is a file name in /etc/cron.d")
                    .hint("use only letters, digits, `_` and `-`; cron skips names with dots"),
            );
        }
    }
    one_line(args, "name", problems);
}

fn validate_job(args: &Value) -> Vec<Problem> {
    let mut problems = Vec::new();
    check_common(args, &mut problems);
    one_line(args, "job", &mut problems);
    for field in FIELDS {
        if text(args, field)
            .is_some_and(|found| found.is_empty() || found.contains(char::is_whitespace))
        {
            problems.push(Problem::new(
                field,
                format!("`{field}` must be one cron field without spaces"),
            ));
        }
    }
    let present = text(args, "state").as_deref() != Some("absent");
    if present && text(args, "job").is_none() {
        problems.push(Problem::new("job", "`cron.job` needs `job`"));
    }
    if text(args, "special_time").is_some()
        && let Some(field) = FIELDS.iter().find(|field| text(args, field).is_some())
    {
        problems.push(Problem::new(
            *field,
            format!("give `special_time` or `{field}`, not both"),
        ));
    }
    problems
}

fn validate_env(args: &Value) -> Vec<Problem> {
    let mut problems = Vec::new();
    check_common(args, &mut problems);
    one_line(args, "value", &mut problems);
    let name = text(args, "name").unwrap_or_default();
    let valid = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid {
        problems.push(Problem::new(
            "name",
            "`name` must be a variable name such as `MAILTO`",
        ));
    }
    if text(args, "state").as_deref() != Some("absent") && text(args, "value").is_none() {
        problems.push(Problem::new("value", "`cron.env` needs `value`"));
    }
    problems
}

fn apply(
    table: &Table,
    check: bool,
    what: Text,
    line: Option<&str>,
    edit: impl FnOnce(&mut Vec<String>) -> Option<Edit>,
) -> Result<Outcome> {
    let before = table.load()?;
    if before.is_none() && line.is_none() {
        return Ok(Outcome::unchanged());
    }
    let mut found = lines(before.as_deref().unwrap_or_default());
    let Some(done) = edit(&mut found) else {
        return Ok(Outcome::unchanged().with("line", line.unwrap_or_default()));
    };
    if !check {
        table.save(&found)?;
    }
    let (effect, verb, link) = match done {
        Edit::Added => (Effect::Add, "add", " to "),
        Edit::Updated => (Effect::Update, "update", " in "),
        Edit::Removed => (Effect::Remove, "remove", " from "),
    };
    let text = what.plain(link).path(table.shown());
    Ok(Outcome::unchanged()
        .change(effect, verb, text)
        .with("line", line.unwrap_or_default()))
}

struct Cron;

impl Package for Cron {
    fn validate(module: &str, args: &Value) -> Vec<Problem> {
        match module {
            "job" => validate_job(args),
            "env" => validate_env(args),
            _ => Vec::new(),
        }
    }

    fn run(module: &str, args: &Value, check: bool) -> Result<Outcome> {
        match module {
            "job" => {
                let job: Job = from_value(args)?;
                let table = Table::new(job.user.as_deref(), job.cron_file.as_deref());
                if table.is_file() && job.state == State::Present && job.user.is_none() {
                    return Err(Error::failed("a job in a cron file needs `user`"));
                }
                let line = match job.state {
                    State::Present => job_line(&job, table.is_file()),
                    State::Absent => None,
                };
                let what = Text::new().plain("the job ").name(&job.name);
                apply(&table, check, what, line.as_deref(), |found| {
                    set_job(found, &job.name, line.as_deref())
                })
            }
            "env" => {
                let env: Env = from_value(args)?;
                let table = Table::new(env.user.as_deref(), env.cron_file.as_deref());
                let line = match (env.state, &env.value) {
                    (State::Present, Some(value)) => Some(format!("{}={value}", env.name)),
                    _ => None,
                };
                let what = Text::new().name(&env.name);
                apply(&table, check, what, line.as_deref(), |found| {
                    set_env(found, &env.name, line.as_deref())
                })
            }
            other => Err(Error::failed(format!(
                "the cron package has no module `{other}`"
            ))),
        }
    }
}

ember_module::package!(Cron);

#[cfg(test)]
mod tests {
    use super::table::{lines, set_env, set_job};
    use super::{Job, State, job_line};

    fn job() -> Job {
        Job {
            name: "backup".to_owned(),
            job: Some("/usr/local/bin/backup".to_owned()),
            minute: Some("30".to_owned()),
            hour: Some("2".to_owned()),
            day: None,
            month: None,
            weekday: None,
            special_time: None,
            user: None,
            cron_file: None,
            disabled: false,
            state: State::Present,
        }
    }

    #[test]
    fn job_lines_follow_the_schedule() {
        assert_eq!(
            job_line(&job(), false).unwrap(),
            "30 2 * * * /usr/local/bin/backup"
        );
        let special = Job {
            special_time: Some("reboot".to_owned()),
            minute: None,
            hour: None,
            user: Some("app".to_owned()),
            disabled: true,
            ..job()
        };
        assert_eq!(
            job_line(&special, true).unwrap(),
            "#@reboot app /usr/local/bin/backup"
        );
    }

    #[test]
    fn jobs_are_found_by_their_marker() {
        let mut table = lines("MAILTO=ops\n# m h dom mon dow command\n0 * * * * other\n");
        assert!(set_job(&mut table, "backup", Some("30 2 * * * backup")).is_some());
        assert_eq!(
            table,
            [
                "MAILTO=ops",
                "# m h dom mon dow command",
                "0 * * * * other",
                "#Ember: backup",
                "30 2 * * * backup"
            ]
        );
        assert!(set_job(&mut table, "backup", Some("30 2 * * * backup")).is_none());
        assert!(set_job(&mut table, "backup", Some("0 3 * * * backup")).is_some());
        assert_eq!(table.last().map(String::as_str), Some("0 3 * * * backup"));
        assert!(set_job(&mut table, "backup", None).is_some());
        assert_eq!(
            table,
            ["MAILTO=ops", "# m h dom mon dow command", "0 * * * * other"]
        );
        assert!(set_job(&mut table, "backup", None).is_none());
    }

    #[test]
    fn variables_are_kept_at_the_top() {
        let mut table = lines("MAILTO=ops\n#Ember: backup\n30 2 * * * backup\n");
        assert!(set_env(&mut table, "PATH", Some("PATH=/usr/bin:/bin")).is_some());
        assert_eq!(
            table,
            [
                "MAILTO=ops",
                "PATH=/usr/bin:/bin",
                "#Ember: backup",
                "30 2 * * * backup"
            ]
        );
        assert!(set_env(&mut table, "MAILTO", Some("MAILTO=ops")).is_none());
        assert!(set_env(&mut table, "MAILTO", Some("MAILTO=root")).is_some());
        assert_eq!(table.first().map(String::as_str), Some("MAILTO=root"));
        assert!(set_env(&mut table, "MAILTO", None).is_some());
        assert_eq!(table.len(), 3);
    }
}
