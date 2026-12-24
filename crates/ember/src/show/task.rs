use super::parts::{
    self, change, diff, failure, label, label_text, outcome, output, place, plain_place,
    plain_title, title,
};
use super::{Canvas, Task, source};
use crate::console::{self, Paint, Symbol};
use crate::report::{Changes, Entry, Outcome, Problem, Report, Status};

const SHOWN_CHANGES: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum View {
    Compact,
    Verbose,
    Everything,
}

impl From<u8> for View {
    fn from(verbosity: u8) -> Self {
        match verbosity {
            0 => Self::Compact,
            1 => Self::Verbose,
            _ => Self::Everything,
        }
    }
}
const HIDDEN: &str = "details hidden because they contain secrets";

pub(super) fn render(canvas: &mut Canvas, task: &Task<'_>, reports: &[Report], view: View) {
    if view == View::Compact {
        compact(canvas, task, reports);
    } else {
        detailed(canvas, task, reports, view);
    }
    source::context(canvas, task, reports, "    ");
}

fn detailed(canvas: &mut Canvas, task: &Task<'_>, reports: &[Report], view: View) {
    let name = parts::name(task, reports);
    let heading = match (task.handler, task.role) {
        (Some(_), Some(role)) => format!("handler {role}.{name}"),
        (Some(_), None) => format!("handler {name}"),
        (None, _) => format!("task {name}"),
    };
    let (kind, rest) = heading.split_once(' ').unwrap_or(("", &heading));
    let line = format!(
        "{} {}  {}  {}",
        canvas.paint(Paint::Dim, kind),
        canvas.paint(Paint::Bold, rest),
        canvas.paint(Paint::Dim, &format!("({})", task.origin)),
        canvas.paint(Paint::Dim, &console::seconds(parts::elapsed(reports)))
    );
    canvas.line(line);
    for report in reports {
        let host = format!("{:width$}", report.host, width = task.width);
        for entry in &report.entries {
            let mut lines = outcome(canvas, &entry.outcome, entry.attempts, task);
            let head = if lines.is_empty() {
                String::new()
            } else {
                lines.remove(0)
            };
            let line = format!("  {host}  {head}{}", label(canvas, entry.label.as_ref()));
            canvas.line(line);
            match &entry.changes {
                _ if matches!(entry.outcome, Outcome::Ok(_)) => {}
                Changes::Listed(changes) => {
                    lines.extend(changes.iter().map(|found| change(canvas, found)));
                }
                Changes::Hidden => lines.push(canvas.paint(Paint::Dim, HIDDEN)),
            }
            lines.extend(details(canvas, task, entry, view));
            for line in lines {
                canvas.line(format!("    {line}"));
            }
        }
        report_notes(canvas, report, &format!("  {host}  "));
    }
}

fn worth(report: &Report) -> bool {
    report.lost.is_some()
        || !report.problems.is_empty()
        || matches!(report.status, Status::Changed | Status::Failed)
        || report
            .entries
            .iter()
            .any(|entry| entry.outcome.unknown() || matches!(entry.outcome, Outcome::Ok(Some(_))))
}

fn compact(canvas: &mut Canvas, task: &Task<'_>, reports: &[Report]) {
    let name = parts::name(task, reports);
    let shown: Vec<&Report> = reports.iter().filter(|report| worth(report)).collect();
    if shown.is_empty() {
        quiet_line(canvas, task, reports, name);
        return;
    }
    let ignore = task.ignore_errors;
    let failed = shown
        .iter()
        .any(|report| report.lost.is_some() || (report.status == Status::Failed && !ignore));
    let changed = shown.iter().any(|report| report.status == Status::Changed);
    let ignored = shown
        .iter()
        .any(|report| report.status == Status::Failed && ignore);
    let unknown = shown
        .iter()
        .any(|report| report.entries.iter().any(|entry| entry.outcome.unknown()));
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
    let line = format!(
        "{} {}  {}",
        canvas.paint(tone, canvas.symbol(mark)),
        title(canvas, task, name, failed),
        place(canvas, task, parts::elapsed(shown.iter().copied()))
    );
    canvas.line(line);
    for report in shown {
        let indent = if task.single {
            "    "
        } else {
            let host = format!("    {}", canvas.paint(Paint::Bold, &report.host));
            canvas.line(host);
            "      "
        };
        for line in summary(canvas, task, report) {
            canvas.line(format!("{indent}{line}"));
        }
        report_notes(canvas, report, indent);
    }
}

fn quiet_line(canvas: &mut Canvas, task: &Task<'_>, reports: &[Report], name: &str) {
    let elapsed = parts::elapsed(reports);
    let skipped = reports
        .iter()
        .all(|report| report.status == Status::Skipped);
    if !skipped {
        let line = format!(
            "{} {}  {}",
            canvas.paint(Paint::Ok, canvas.symbol(Symbol::Ok)),
            title(canvas, task, name, false),
            place(canvas, task, elapsed)
        );
        canvas.line(line);
        return;
    }
    let reasons: Vec<String> = reports
        .iter()
        .filter_map(|report| report.entries.first())
        .filter_map(|entry| match &entry.outcome {
            Outcome::Skipped(skip) => Some(skip.text().to_string()),
            _ => None,
        })
        .collect();
    let reason = match reasons.split_first() {
        Some((first, rest)) if rest.iter().all(|other| other == first) => {
            format!("skipped: {first}")
        }
        _ => "skipped".to_owned(),
    };
    let line = canvas.paint(
        Paint::Dim,
        &format!(
            "{} {}  {}  {reason}",
            canvas.symbol(Symbol::Quiet),
            plain_title(canvas, task, name),
            plain_place(task, elapsed)
        ),
    );
    canvas.line(line);
}

fn summary(canvas: &Canvas, task: &Task<'_>, report: &Report) -> Vec<String> {
    let mut lines = Vec::new();
    let mut listed: Vec<String> = Vec::new();
    let mut more = 0;
    let mut hidden = false;
    let mut unknown: Vec<String> = Vec::new();
    for entry in &report.entries {
        match &entry.outcome {
            Outcome::Failed(found) => {
                let mut failed = failure(canvas, found, task);
                if let Some(first) = failed.first_mut() {
                    first.push_str(&label(canvas, entry.label.as_ref()));
                }
                lines.extend(failed);
                lines.extend(details(canvas, task, entry, View::Compact));
            }
            Outcome::Changed => {
                let changes: Vec<String> = match &entry.changes {
                    Changes::Hidden => {
                        hidden = true;
                        Vec::new()
                    }
                    Changes::Listed(changes) if changes.is_empty() => entry
                        .label
                        .iter()
                        .map(|shown| {
                            format!(
                                "{} {}",
                                canvas.paint(Paint::Changed, "~"),
                                label_text(canvas, shown)
                            )
                        })
                        .collect(),
                    Changes::Listed(changes) => {
                        changes.iter().map(|found| change(canvas, found)).collect()
                    }
                };
                for line in changes {
                    if listed.contains(&line) {
                        continue;
                    }
                    if listed.len() < SHOWN_CHANGES {
                        lines.push(line.clone());
                    } else {
                        more += 1;
                    }
                    listed.push(line);
                }
                lines.extend(details(canvas, task, entry, View::Compact));
            }
            Outcome::Ok(Some(said)) => lines.extend(parts::said(said)),
            Outcome::Skipped(skip) if entry.outcome.unknown() => {
                let reason = canvas.paint(Paint::Unknown, &skip.text().to_string());
                if !unknown.contains(&reason) {
                    unknown.push(reason);
                }
            }
            Outcome::Ok(None) | Outcome::Skipped(_) => {}
        }
    }
    if hidden {
        lines.push(canvas.paint(Paint::Dim, HIDDEN));
    }
    if more > 0 {
        lines.push(canvas.paint(
            Paint::Dim,
            &format!("{} {more} more (-v shows all)", canvas.symbol(Symbol::More)),
        ));
    }
    lines.extend(unknown);
    lines
}

fn details(canvas: &Canvas, task: &Task<'_>, entry: &Entry, view: View) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(found) = &entry.diff {
        lines.extend(diff(canvas, found));
    }
    let failed = matches!(entry.outcome, Outcome::Failed(_));
    if let Some(found) = entry
        .output
        .as_ref()
        .filter(|_| failed || view != View::Compact)
    {
        lines.extend(output(canvas, found, task.secret, view != View::Everything));
    }
    lines
}

fn report_notes(canvas: &mut Canvas, report: &Report, lead: &str) {
    for problem in &report.problems {
        let text = match problem {
            Problem::NotRemembered(message) => {
                format!("could not remember the notified handlers: {message}")
            }
            Problem::NotCleared(message) => {
                format!("could not clear the pending handler: {message}")
            }
        };
        let line = format!("{lead}{}", canvas.paint(Paint::Changed, &text));
        canvas.line(line);
    }
    if let Some(message) = &report.lost {
        let line = format!(
            "{lead}{}",
            canvas.paint(Paint::Failed, &format!("unreachable: {message}"))
        );
        canvas.line(line);
    }
}
