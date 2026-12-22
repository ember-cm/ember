use std::path::Path;
use std::time::Duration;

use crate::console::{self, Paint, Symbol, paint, say, symbol};
use crate::plan::Step;

const SHOWN_CHANGES: usize = 5;
const SNIPPET_LINES: usize = 8;
const SLOW: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Changed,
    Skipped,
    Failed,
}

pub struct Shown {
    pub status: Status,
    pub text: String,
    pub label: Option<String>,
    pub changes: Vec<String>,
    pub diff: Vec<String>,
    pub details: Vec<String>,
    pub message: Option<String>,
    pub unknown: bool,
}

pub struct Report {
    pub host: String,
    pub name: String,
    pub status: Status,
    pub items: Vec<Shown>,
    pub problems: Vec<String>,
    pub lost: Option<String>,
    pub elapsed: Duration,
    pub origins: Vec<String>,
}

pub struct Task<'a> {
    pub step: &'a Step,
    pub header: String,
    pub name: String,
    pub root: &'a Path,
    pub width: usize,
    pub single: bool,
}

pub fn task(task: &Task<'_>, reports: &[Report]) {
    if console::verbose() {
        verbose(task, reports);
    } else {
        quiet(task, reports);
    }
}

fn verbose(task: &Task<'_>, reports: &[Report]) {
    say(&format!(
        "{}  ({})",
        task.header,
        paint(Paint::Dim, &task.step.origin.to_string())
    ));
    for report in reports {
        let host = format!("{:width$}", report.host, width = task.width);
        for item in &report.items {
            let label = item
                .label
                .as_ref()
                .map(|label| format!("  ({label})"))
                .unwrap_or_default();
            let text = match item.status {
                Status::Changed => paint(Paint::Changed, &item.text),
                Status::Failed => paint(Paint::Failed, &item.text),
                Status::Ok | Status::Skipped => item.text.clone(),
            };
            say(&format!("  {host}  {text}{label}"));
            for change in &item.changes {
                say(&format!("    {} {change}", paint(Paint::Changed, "~")));
            }
            for line in item.diff.iter().chain(&item.details) {
                say(&format!("    {line}"));
            }
        }
        for problem in &report.problems {
            say(&format!("  {host}  {problem}"));
        }
        if let Some(message) = &report.lost {
            say(&format!(
                "  {host}  {}",
                paint(Paint::Failed, &format!("unreachable: {message}"))
            ));
        }
    }
    context(task, reports, "    ");
}

fn worth(report: &Report) -> bool {
    report.lost.is_some()
        || !report.problems.is_empty()
        || matches!(report.status, Status::Changed | Status::Failed)
        || report
            .items
            .iter()
            .any(|item| item.unknown || item.message.is_some())
}

fn quiet(task: &Task<'_>, reports: &[Report]) {
    let shown: Vec<&Report> = reports.iter().filter(|report| worth(report)).collect();
    if shown.is_empty() {
        let elapsed = reports
            .iter()
            .map(|report| report.elapsed)
            .max()
            .unwrap_or_default();
        let mut place = format!("{}:{}", task.step.origin.file, task.step.origin.line);
        if elapsed >= SLOW {
            place.push_str(&format!("  {}", console::seconds(elapsed)));
        }
        let skipped = reports
            .iter()
            .all(|report| report.status == Status::Skipped);
        if !skipped {
            say(&format!(
                "{} {}{}  {}",
                paint(Paint::Ok, symbol(Symbol::Ok)),
                task.name,
                handler(task),
                paint(Paint::Dim, &place)
            ));
            return;
        }
        let reasons: Vec<&str> = reports
            .iter()
            .filter_map(|report| report.items.first())
            .map(|item| item.text.as_str())
            .collect();
        let reason = match reasons.split_first() {
            Some((first, rest)) if rest.iter().all(|other| other == first) => format!("  {first}"),
            _ => "  skipped".to_owned(),
        };
        say(&paint(
            Paint::Dim,
            &format!(
                "{} {}{}  {place}{reason}",
                symbol(Symbol::Quiet),
                task.name,
                handler(task)
            ),
        ));
        return;
    }
    let ignore = task.step.ignore_errors;
    let failed = shown
        .iter()
        .any(|report| report.lost.is_some() || (report.status == Status::Failed && !ignore));
    let changed = shown.iter().any(|report| report.status == Status::Changed);
    let ignored = shown
        .iter()
        .any(|report| report.status == Status::Failed && ignore);
    let unknown = shown
        .iter()
        .any(|report| report.items.iter().any(|item| item.unknown));
    let (mark, tone) = if failed {
        (Symbol::Failed, Paint::Failed)
    } else if changed {
        (Symbol::Changed, Paint::Changed)
    } else if ignored {
        (Symbol::Failed, Paint::Changed)
    } else if unknown {
        (Symbol::Unknown, Paint::Unknown)
    } else {
        (Symbol::Info, Paint::Bold)
    };
    let elapsed = shown
        .iter()
        .map(|report| report.elapsed)
        .max()
        .unwrap_or_default();
    let origin = &task.step.origin;
    let header = format!(
        "{} {}{}",
        paint(tone, symbol(mark)),
        task.name,
        handler(task)
    );
    let mut place = format!("{}:{}", origin.file, origin.line);
    if elapsed >= SLOW {
        place.push_str(&format!("  {}", console::seconds(elapsed)));
    }
    say(&format!("{header}  {}", paint(Paint::Dim, &place)));
    for report in shown {
        let indent = if task.single {
            "    "
        } else {
            say(&format!("    {}", report.host));
            "      "
        };
        host_lines(task, report, indent);
    }
    if failed {
        context(task, reports, "    ");
    }
}

fn handler(task: &Task<'_>) -> String {
    if task.step.handler.is_some() {
        paint(Paint::Dim, " (handler)")
    } else {
        String::new()
    }
}

fn host_lines(task: &Task<'_>, report: &Report, indent: &str) {
    let mut shown = 0;
    let mut more = 0;
    let mut unknown = 0;
    let mut hidden = false;
    let mut seen: Vec<String> = Vec::new();
    for item in &report.items {
        let label = item
            .label
            .as_ref()
            .map(|label| format!("  ({label})"))
            .unwrap_or_default();
        match item.status {
            Status::Failed => {
                say(&format!(
                    "{indent}{}{label}",
                    paint(Paint::Failed, &item.text)
                ));
                for line in &item.details {
                    say(&format!("{indent}{line}"));
                }
            }
            Status::Changed => {
                if task.step.secret {
                    hidden = true;
                }
                let lines: Vec<String> = if item.changes.is_empty() {
                    item.label.iter().cloned().collect()
                } else {
                    item.changes.clone()
                };
                for line in lines {
                    if seen.contains(&line) {
                        continue;
                    }
                    seen.push(line.clone());
                    if shown < SHOWN_CHANGES {
                        say(&format!("{indent}{} {line}", paint(Paint::Changed, "~")));
                        shown += 1;
                    } else {
                        more += 1;
                    }
                }
                for line in &item.diff {
                    say(&format!("{indent}{line}"));
                }
            }
            Status::Ok => {
                if let Some(message) = &item.message {
                    for line in message.lines() {
                        say(&format!("{indent}{line}"));
                    }
                }
            }
            Status::Skipped => {
                if item.unknown {
                    unknown += 1;
                }
            }
        }
    }
    if hidden {
        say(&format!(
            "{indent}{}",
            paint(Paint::Dim, "details hidden: the task is secret")
        ));
    }
    if more > 0 {
        say(&format!(
            "{indent}{}",
            paint(
                Paint::Dim,
                &format!("{} {more} more (-v shows all)", symbol(Symbol::More))
            )
        ));
    }
    if unknown > 0 && !matches!(report.status, Status::Changed | Status::Failed) {
        let items = if unknown > 1 {
            format!(" ({unknown} items)")
        } else {
            String::new()
        };
        say(&format!(
            "{indent}{}",
            paint(
                Paint::Unknown,
                &format!("not run in check mode, the result is unknown{items}")
            )
        ));
    }
    for problem in &report.problems {
        say(&format!("{indent}{}", paint(Paint::Changed, problem)));
    }
    if let Some(message) = &report.lost {
        say(&format!(
            "{indent}{}",
            paint(Paint::Failed, &format!("unreachable: {message}"))
        ));
    }
}

fn context(task: &Task<'_>, reports: &[Report], indent: &str) {
    if task.step.ignore_errors {
        return;
    }
    let Some(failed) = reports
        .iter()
        .find(|report| report.status == Status::Failed)
    else {
        return;
    };
    let origin = &task.step.origin;
    let lines = if task.step.secret {
        Vec::new()
    } else {
        snippet(&task.root.join(&*origin.file), origin.line, origin.column)
    };
    if lines.is_empty() && failed.origins.is_empty() && !task.step.secret {
        return;
    }
    let last = origin.line as usize + lines.len().saturating_sub(1);
    let gutter = indent.len() + last.to_string().len();
    let pad = " ".repeat(gutter + 1);
    say(&format!(
        "{pad}{} {}",
        paint(Paint::Dim, symbol(Symbol::Top)),
        paint(Paint::Dim, &format!("{}:{}", origin.file, origin.line))
    ));
    for (offset, line) in lines.iter().enumerate() {
        let number = match line {
            Some(_) => (origin.line as usize + offset).to_string(),
            None => String::new(),
        };
        let text = line
            .clone()
            .unwrap_or_else(|| symbol(Symbol::More).to_owned());
        say(&format!(
            "{} {} {text}",
            paint(Paint::Dim, &format!("{number:>gutter$}")),
            paint(Paint::Dim, symbol(Symbol::Bar))
        ));
    }
    let bottom = symbol(Symbol::Bottom);
    if failed.origins.is_empty() {
        say(&format!("{pad}{}", paint(Paint::Dim, bottom)));
    }
    for (index, found) in failed.origins.iter().enumerate() {
        let lead = if index == 0 {
            bottom.to_owned()
        } else {
            " ".repeat(bottom.chars().count())
        };
        say(&format!("{pad}{} {found}", paint(Paint::Dim, &lead)));
    }
}

fn snippet(path: &Path, line: u32, column: u32) -> Vec<Option<String>> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let first = (line as usize).saturating_sub(1);
    let inner = (column as usize).saturating_sub(1);
    let mut lines: Vec<&str> = Vec::new();
    for (index, current) in text.lines().enumerate().skip(first) {
        let depth = current.len() - current.trim_start().len();
        if index > first && !current.trim().is_empty() && depth < inner {
            break;
        }
        lines.push(current);
    }
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    let mut shown: Vec<Option<String>> = lines
        .iter()
        .take(SNIPPET_LINES)
        .map(|line| Some((*line).to_owned()))
        .collect();
    if lines.len() > SNIPPET_LINES {
        shown.pop();
        shown.push(None);
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::snippet;

    #[test]
    fn a_snippet_covers_one_task() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tasks.yml");
        std::fs::write(
            &file,
            "- name: First\n  apt:\n    name: x\n\n- name: Second\n  command: y\n",
        )
        .unwrap();
        let lines: Vec<String> = snippet(&file, 1, 3).into_iter().flatten().collect();
        assert_eq!(lines, ["- name: First", "  apt:", "    name: x"]);
        let long = (0..12)
            .map(|index| format!("    line{index}: x\n"))
            .collect::<String>();
        std::fs::write(&file, format!("- name: Long\n  copy:\n{long}")).unwrap();
        let lines = snippet(&file, 1, 3);
        assert_eq!(lines.len(), 8);
        assert_eq!(lines.last(), Some(&None));
    }
}
