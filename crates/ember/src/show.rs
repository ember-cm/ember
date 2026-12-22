use std::path::Path;
use std::time::Duration;

use ember_protocol::{Change, Effect};

use crate::console::{self, Paint, Symbol, paint, say, symbol};
use crate::plan::Step;

pub const HIDDEN: &str = "details hidden because the arguments contain secrets";
const SHOWN_CHANGES: usize = 5;
const SNIPPET_LINES: usize = 8;
const SLOW: Duration = Duration::from_millis(500);
const SLOWER: Duration = Duration::from_secs(10);
const CONDITIONS: [&str; 5] = ["when", "loop", "until", "failed_when", "changed_when"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub path: String,
    pub place: String,
}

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
    pub changes: Vec<Change>,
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
    pub origins: Vec<Source>,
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
    let (kind, name) = task.header.split_once(' ').unwrap_or(("", &task.header));
    say(&format!(
        "{} {}  {}",
        paint(Paint::Dim, kind),
        paint(Paint::Bold, name),
        paint(Paint::Dim, &format!("({})", task.step.origin))
    ));
    for report in reports {
        let host = format!("{:width$}", report.host, width = task.width);
        for item in &report.items {
            let label = item
                .label
                .as_ref()
                .map(|label| paint(Paint::Dim, &format!("  ({label})")))
                .unwrap_or_default();
            let tone = match item.status {
                Status::Ok => Paint::Ok,
                Status::Changed => Paint::Changed,
                Status::Failed => Paint::Error,
                Status::Skipped if item.unknown => Paint::Unknown,
                Status::Skipped => Paint::Dim,
            };
            say(&format!("  {host}  {}{label}", paint(tone, &item.text)));
            for change in &item.changes {
                say(&format!("    {}", change_line(change)));
            }
            for line in &item.diff {
                say(&format!("    {}", diff_line(line)));
            }
            for line in &item.details {
                say(&format!("    {line}"));
            }
        }
        for problem in &report.problems {
            say(&format!("  {host}  {}", paint(Paint::Changed, problem)));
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
        let skipped = reports
            .iter()
            .all(|report| report.status == Status::Skipped);
        if !skipped {
            say(&format!(
                "{} {}  {}",
                paint(Paint::Ok, symbol(Symbol::Ok)),
                title(task, false),
                place(task, elapsed)
            ));
            return;
        }
        let mut place = format!("{}:{}", task.step.origin.file, task.step.origin.line);
        if elapsed >= SLOW {
            place.push_str(&format!("  {}", console::seconds(elapsed)));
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
                "{} {}  {place}{reason}",
                symbol(Symbol::Quiet),
                plain_title(task)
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
    say(&format!(
        "{} {}  {}",
        paint(tone, symbol(mark)),
        title(task, failed),
        place(task, elapsed)
    ));
    for report in shown {
        let indent = if task.single {
            "    "
        } else {
            say(&format!("    {}", paint(Paint::Bold, &report.host)));
            "      "
        };
        host_lines(task, report, indent);
    }
    if failed {
        context(task, reports, "    ");
    }
}

fn handler(task: &Task<'_>) -> &'static str {
    if task.step.handler.is_some() {
        " (handler)"
    } else {
        ""
    }
}

fn plain_title(task: &Task<'_>) -> String {
    match &task.step.role {
        Some(role) => format!(
            "{role} {} {}{}",
            symbol(Symbol::Role),
            task.name,
            handler(task)
        ),
        None => format!("{}{}", task.name, handler(task)),
    }
}

fn title(task: &Task<'_>, failed: bool) -> String {
    let name = if failed {
        paint(Paint::Bold, &task.name)
    } else {
        task.name.clone()
    };
    let role = task
        .step
        .role
        .as_ref()
        .map(|role| {
            format!(
                "{} ",
                paint(Paint::Role, &format!("{role} {}", symbol(Symbol::Role)))
            )
        })
        .unwrap_or_default();
    format!("{role}{name}{}", paint(Paint::Dim, handler(task)))
}

fn place(task: &Task<'_>, elapsed: Duration) -> String {
    let origin = &task.step.origin;
    let at = paint(Paint::Dim, &format!("{}:{}", origin.file, origin.line));
    if elapsed < SLOW {
        return at;
    }
    let tone = if elapsed >= SLOWER {
        Paint::Changed
    } else {
        Paint::Dim
    };
    format!("{at}  {}", paint(tone, &console::seconds(elapsed)))
}

pub fn change_line(change: &Change) -> String {
    let (mark, tone) = match change.effect {
        Effect::Add => ("+", Paint::Ok),
        Effect::Update => ("~", Paint::Changed),
        Effect::Remove => ("-", Paint::Failed),
    };
    if !console::colored() {
        return format!("{mark} {}", change.text);
    }
    if change.text == HIDDEN {
        return paint(Paint::Dim, &format!("{mark} {}", change.text));
    }
    let body = change.text.trim_start();
    let pad = &change.text[..change.text.len() - body.len()];
    let (verb, tail) = body.split_once(' ').unwrap_or((body, ""));
    let head = paint(tone, &format!("{mark} {pad}{verb}"));
    if tail.is_empty() {
        head
    } else {
        format!("{head} {}", subjects(tail))
    }
}

fn subjects(text: &str) -> String {
    let (main, details) = match text.rfind(" (") {
        Some(at) if text.ends_with(')') => text.split_at(at),
        _ => (text, ""),
    };
    let mut out = String::new();
    let mut rest = main;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('`') else {
            break;
        };
        out.push_str(&paths(&rest[..start]));
        out.push_str(&paint(Paint::Bold, &after[..end]));
        rest = &after[end + 1..];
    }
    out.push_str(&paths(rest));
    if !details.is_empty() {
        out.push(' ');
        out.push_str(&paint(Paint::Dim, details.trim_start()));
    }
    out
}

fn paths(text: &str) -> String {
    text.split(' ')
        .map(|word| {
            if word.starts_with('/') {
                let path = word.trim_end_matches([',', ':', ';']);
                format!("{}{}", paint(Paint::Bold, path), &word[path.len()..])
            } else {
                word.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn diff_line(line: &str) -> String {
    let tone = if line.starts_with("---") || line.starts_with("+++") {
        Paint::Dim
    } else if line.starts_with("@@") {
        Paint::Name
    } else if line.starts_with('+') {
        Paint::Ok
    } else if line.starts_with('-') {
        Paint::Failed
    } else {
        return line.to_owned();
    };
    paint(tone, line)
}

fn host_lines(task: &Task<'_>, report: &Report, indent: &str) {
    let mut shown = 0;
    let mut more = 0;
    let mut unknown = 0;
    let mut hidden = false;
    let mut seen: Vec<Change> = Vec::new();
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
                    paint(Paint::Error, &item.text)
                ));
                for line in &item.details {
                    say(&format!("{indent}{line}"));
                }
            }
            Status::Changed => {
                if task.step.secret {
                    hidden = true;
                }
                let lines: Vec<Change> = if item.changes.is_empty() {
                    item.label.iter().map(Change::update).collect()
                } else {
                    item.changes.clone()
                };
                for line in lines {
                    if seen.contains(&line) {
                        continue;
                    }
                    if shown < SHOWN_CHANGES {
                        say(&format!("{indent}{}", change_line(&line)));
                        shown += 1;
                    } else {
                        more += 1;
                    }
                    seen.push(line);
                }
                for line in &item.diff {
                    say(&format!("{indent}{}", diff_line(line)));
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
        paint(Paint::Frame, symbol(Symbol::Top)),
        paint(Paint::Dim, &format!("{}:{}", origin.file, origin.line))
    ));
    let names: Vec<&str> = failed
        .origins
        .iter()
        .map(|source| source.path.as_str())
        .collect();
    for (offset, line) in lines.iter().enumerate() {
        let number = match line {
            Some(_) => (origin.line as usize + offset).to_string(),
            None => String::new(),
        };
        let text = line.as_deref().map_or_else(
            || symbol(Symbol::More).to_owned(),
            |line| mark_names(line, &names),
        );
        say(&format!(
            "{} {} {text}",
            paint(Paint::Frame, &format!("{number:>gutter$}")),
            paint(Paint::Frame, symbol(Symbol::Bar))
        ));
    }
    let bottom = symbol(Symbol::Bottom);
    if failed.origins.is_empty() {
        say(&format!("{pad}{}", paint(Paint::Frame, bottom)));
    }
    for (index, found) in failed.origins.iter().enumerate() {
        let lead = if index == 0 {
            bottom.to_owned()
        } else {
            " ".repeat(bottom.chars().count())
        };
        let path = if console::colored() {
            paint(Paint::Name, &found.path)
        } else {
            format!("`{}`", found.path)
        };
        say(&format!(
            "{pad}{} {path} {} {}",
            paint(Paint::Frame, &lead),
            paint(Paint::Dim, "is set in"),
            found.place
        ));
    }
}

fn mark_names(line: &str, names: &[&str]) -> String {
    if names.is_empty() || !console::colored() {
        return line.to_owned();
    }
    let mut regions = Vec::new();
    for (open, close) in [("{{", "}}"), ("{%", "%}")] {
        let mut from = 0;
        while let Some(found) = line[from..].find(open) {
            let start = from + found + open.len();
            let end = line[start..]
                .find(close)
                .map_or(line.len(), |end| start + end);
            regions.push((start, end));
            from = end;
        }
    }
    let key = line.trim_start().trim_start_matches('-').trim_start();
    if let (Some((name, _)), Some(colon)) = (key.split_once(':'), line.find(':')) {
        if CONDITIONS.contains(&name) && regions.is_empty() {
            regions.push((colon + 1, line.len()));
        }
    }
    regions.sort_unstable();
    let mut out = String::new();
    let mut at = 0;
    for (start, end) in regions {
        if start < at {
            continue;
        }
        out.push_str(&line[at..start]);
        out.push_str(&mark_words(&line[start..end], names));
        at = end;
    }
    out.push_str(&line[at..]);
    out
}

fn mark_words(text: &str, names: &[&str]) -> String {
    let inner = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::new();
    let mut rest = text;
    loop {
        let mut best: Option<(usize, &str)> = None;
        for name in names {
            let mut from = 0;
            while let Some(found) = rest[from..].find(name) {
                let at = from + found;
                let before = rest[..at].chars().next_back();
                let after = rest[at + name.len()..].chars().next();
                if !before.is_some_and(|c| inner(c) || c == '.') && !after.is_some_and(inner) {
                    if best.is_none_or(|(first, _)| at < first) {
                        best = Some((at, name));
                    }
                    break;
                }
                from = at + name.len();
            }
        }
        let Some((at, name)) = best else {
            break;
        };
        out.push_str(&rest[..at]);
        out.push_str(&paint(Paint::Name, name));
        rest = &rest[at + name.len()..];
    }
    out.push_str(rest);
    out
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
