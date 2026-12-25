use std::path::Path;

use super::{Canvas, Task};
use crate::console::{Paint, Symbol};
use crate::report::{Report, Status};

const SNIPPET_LINES: usize = 8;

pub(super) fn context(canvas: &mut Canvas, task: &Task<'_>, reports: &[Report], indent: &str) {
    if task.ignore_errors {
        return;
    }
    let Some(failed) = reports
        .iter()
        .find(|report| report.status == Status::Failed)
    else {
        return;
    };
    let origin = task.origin;
    let lines = if task.secret {
        Vec::new()
    } else {
        snippet(&task.root.join(&*origin.file), origin.line, origin.column)
    };
    if lines.is_empty() && failed.sources.is_empty() && !task.secret {
        return;
    }
    let last = origin.line as usize + lines.len().saturating_sub(1);
    let gutter = indent.len() + last.to_string().len();
    let pad = " ".repeat(gutter + 1);
    let top = format!(
        "{pad}{} {}",
        canvas.paint(Paint::Frame, canvas.symbol(Symbol::Top)),
        canvas.paint(Paint::Dim, &format!("{}:{}", origin.file, origin.line))
    );
    canvas.line(top);
    for (offset, line) in lines.iter().enumerate() {
        let number = match line {
            Some(_) => (origin.line as usize + offset).to_string(),
            None => String::new(),
        };
        let text = line
            .clone()
            .unwrap_or_else(|| canvas.symbol(Symbol::More).to_owned());
        let shown = format!(
            "{} {} {text}",
            canvas.paint(Paint::Frame, &format!("{number:>gutter$}")),
            canvas.paint(Paint::Frame, canvas.symbol(Symbol::Bar))
        );
        canvas.line(shown);
    }
    let bottom = canvas.symbol(Symbol::Bottom);
    if failed.sources.is_empty() {
        let line = format!("{pad}{}", canvas.paint(Paint::Frame, bottom));
        canvas.line(line);
    }
    for (index, source) in failed.sources.iter().enumerate() {
        let lead = if index == 0 {
            bottom.to_owned()
        } else {
            " ".repeat(bottom.chars().count())
        };
        let path = if canvas.style.color {
            canvas.paint(Paint::Name, &source.path)
        } else {
            format!("`{}`", source.path)
        };
        let place = match source.place.as_str() {
            "built-in" => canvas.paint(Paint::Dim, "is built in"),
            place => format!("{} {place}", canvas.paint(Paint::Dim, "is set in")),
        };
        let line = format!("{pad}{} {path} {place}", canvas.paint(Paint::Frame, &lead));
        canvas.line(line);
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
