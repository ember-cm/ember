use std::time::Duration;

use ember_protocol::{Change, Effect, Part, Text};

use super::{Canvas, Task};
use crate::console::{self, Paint, Symbol};
use crate::report::{Diff, Failure, Label, Outcome, Report, Said};

const SLOW: Duration = Duration::from_millis(500);
const SLOWER: Duration = Duration::from_secs(10);
const LABEL_WIDTH: usize = 60;
const OUTPUT_LINES: usize = 20;

pub(super) fn name<'a>(task: &'a Task<'_>, reports: &'a [Report]) -> &'a str {
    if let Some(handler) = task.handler {
        return handler;
    }
    match reports.split_first() {
        Some((first, rest)) if rest.iter().all(|report| report.name == first.name) => &first.name,
        _ => task.title,
    }
}

pub(super) fn handler(task: &Task<'_>) -> &'static str {
    if task.handler.is_some() {
        " (handler)"
    } else {
        ""
    }
}

pub(super) fn title(canvas: &Canvas, task: &Task<'_>, name: &str, failed: bool) -> String {
    let name = if failed {
        canvas.paint(Paint::Bold, name)
    } else {
        name.to_owned()
    };
    let role = task
        .role
        .map(|role| {
            let role = format!("{role} {}", canvas.symbol(Symbol::Role));
            format!("{} ", canvas.paint(Paint::Role, &role))
        })
        .unwrap_or_default();
    format!("{role}{name}{}", canvas.paint(Paint::Dim, handler(task)))
}

pub(super) fn plain_title(canvas: &Canvas, task: &Task<'_>, name: &str) -> String {
    match task.role {
        Some(role) => format!(
            "{role} {} {name}{}",
            canvas.symbol(Symbol::Role),
            handler(task)
        ),
        None => format!("{name}{}", handler(task)),
    }
}

fn at(task: &Task<'_>) -> String {
    format!("{}:{}", task.origin.file, task.origin.line)
}

pub(super) fn place(canvas: &Canvas, task: &Task<'_>, elapsed: Duration) -> String {
    let at = canvas.paint(Paint::Dim, &at(task));
    match took(elapsed) {
        None => at,
        Some(time) => {
            let tone = if elapsed >= SLOWER {
                Paint::Changed
            } else {
                Paint::Dim
            };
            format!("{at}  {}", canvas.paint(tone, &time))
        }
    }
}

pub(super) fn plain_place(task: &Task<'_>, elapsed: Duration) -> String {
    match took(elapsed) {
        None => at(task),
        Some(time) => format!("{}  {time}", at(task)),
    }
}

fn took(elapsed: Duration) -> Option<String> {
    (elapsed >= SLOW).then(|| console::seconds(elapsed))
}

pub(super) fn elapsed<'a>(reports: impl IntoIterator<Item = &'a Report>) -> Duration {
    reports
        .into_iter()
        .map(|report| report.elapsed)
        .max()
        .unwrap_or_default()
}

pub(super) fn text(canvas: &Canvas, text: &Text) -> String {
    if !canvas.style.color {
        return text.to_string();
    }
    let mut out = String::new();
    for part in text.parts() {
        match part {
            Part::Plain(plain) => out.push_str(plain),
            Part::Name(name) | Part::Path(name) => out.push_str(&canvas.paint(Paint::Bold, name)),
            Part::Detail(detail) => {
                out.push(' ');
                out.push_str(&canvas.paint(Paint::Dim, &format!("({detail})")));
            }
        }
    }
    out
}

pub(super) fn change(canvas: &Canvas, change: &Change) -> String {
    let (mark, tone) = match change.effect {
        Effect::Add => ("+", Paint::Ok),
        Effect::Update => ("~", Paint::Changed),
        Effect::Remove => ("-", Paint::Failed),
    };
    let head = canvas.paint(tone, &format!("{mark} {}", change.verb));
    if change.text.is_empty() {
        head
    } else {
        format!("{head} {}", text(canvas, &change.text))
    }
}

pub(super) fn label_text(canvas: &Canvas, label: &Label) -> String {
    match label {
        Label::Hidden => "hidden".to_owned(),
        Label::Shown(text) if text.is_empty() => "''".to_owned(),
        Label::Shown(text) if text.chars().count() > LABEL_WIDTH => {
            let cut: String = text.chars().take(LABEL_WIDTH).collect();
            format!("{cut}{}", canvas.symbol(Symbol::More))
        }
        Label::Shown(text) => text.clone(),
    }
}

pub(super) fn label(canvas: &Canvas, label: Option<&Label>) -> String {
    label.map_or_else(String::new, |label| {
        canvas.paint(Paint::Dim, &format!("  ({})", label_text(canvas, label)))
    })
}

pub(super) fn diff(canvas: &Canvas, diff: &Diff) -> Vec<String> {
    match diff {
        Diff::Hidden => {
            vec![canvas.paint(Paint::Dim, "content hidden because it contains secrets")]
        }
        Diff::Binary => vec!["binary content changed".to_owned()],
        Diff::Lines { lines, more } => lines
            .iter()
            .map(|line| {
                let tone = if line.starts_with("---") || line.starts_with("+++") {
                    Paint::Dim
                } else if line.starts_with("@@") {
                    Paint::Name
                } else if line.starts_with('+') {
                    Paint::Ok
                } else if line.starts_with('-') {
                    Paint::Failed
                } else {
                    return line.clone();
                };
                canvas.paint(tone, line)
            })
            .chain(
                (*more > 0).then(|| format!("{} {more} more lines", canvas.symbol(Symbol::More))),
            )
            .collect(),
    }
}

pub(super) fn output(canvas: &Canvas, output: &str, secret: bool, cut: bool) -> Vec<String> {
    if secret {
        return vec![canvas.paint(Paint::Dim, "output hidden because the task is secret")];
    }
    let all: Vec<&str> = output.lines().collect();
    let skipped = if cut {
        all.len().saturating_sub(OUTPUT_LINES)
    } else {
        0
    };
    let mut lines: Vec<String> = all
        .iter()
        .skip(skipped)
        .map(|line| format!("| {line}"))
        .collect();
    if skipped > 0 {
        lines.insert(
            0,
            format!(
                "| {} {skipped} earlier lines (-vv shows all)",
                canvas.symbol(Symbol::More)
            ),
        );
    }
    lines
}

pub(super) fn failure(canvas: &Canvas, failure: &Failure, task: &Task<'_>) -> Vec<String> {
    let ignored = if task.ignore_errors { " (ignored)" } else { "" };
    let line = match failure {
        Failure::Exit { code, message } => match message {
            Some(message) if !task.secret => {
                format!("failed{ignored} with exit code {code}: {message}")
            }
            _ => format!("failed{ignored} with exit code {code}"),
        },
        _ if task.secret => {
            format!("failed{ignored}: the reason is hidden because the task is secret")
        }
        other => format!("failed{ignored}: {}", other.text()),
    };
    line.lines()
        .map(|line| canvas.paint(Paint::Error, line))
        .collect()
}

pub(super) fn outcome(
    canvas: &Canvas,
    outcome: &Outcome,
    attempts: usize,
    task: &Task<'_>,
) -> Vec<String> {
    let after = if attempts > 1 {
        format!(" after {attempts} attempts")
    } else {
        String::new()
    };
    match outcome {
        Outcome::Ok(None) => vec![canvas.paint(Paint::Ok, &format!("ok{after}"))],
        Outcome::Ok(Some(said)) => {
            let mut lines = self::said(said);
            if let Some(first) = lines.first_mut() {
                *first = format!("{} {first}", canvas.paint(Paint::Ok, "ok:"));
            }
            lines
        }
        Outcome::Changed => vec![canvas.paint(Paint::Changed, &format!("changed{after}"))],
        Outcome::Skipped(skip) => {
            let tone = if outcome.unknown() {
                Paint::Unknown
            } else {
                Paint::Dim
            };
            vec![canvas.paint(tone, &format!("skipped: {}", skip.text()))]
        }
        Outcome::Failed(failed) => failure(canvas, failed, task),
    }
}

pub(super) fn said(said: &Said) -> Vec<String> {
    said.text().lines().map(str::to_owned).collect()
}
