mod packages;
mod parts;
mod source;
mod task;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::time::Duration;

use ember_model::Origin;
use ember_protocol::Notice;

use crate::console::{self, Paint, Style, Symbol};
use crate::plan::Step;
use crate::report::{Earlier, Ending, Fate, Finished, Report, Tally, Unmet};

pub use packages::{pins, write_lock};

#[derive(Debug)]
pub struct Task<'a> {
    pub title: &'a str,
    pub role: Option<&'a str>,
    pub handler: Option<&'a str>,
    pub origin: &'a Origin,
    pub root: &'a Path,
    pub ignore_errors: bool,
    pub secret: bool,
    pub width: usize,
    pub single: bool,
}

impl<'a> Task<'a> {
    pub fn of(step: &'a Step, root: &'a Path, width: usize, single: bool) -> Self {
        Self {
            title: &step.title,
            role: step.role.as_deref(),
            handler: step.handler.as_ref().map(|info| info.name.as_str()),
            origin: &step.origin,
            root,
            ignore_errors: step.ignore_errors,
            secret: step.secret,
            width,
            single,
        }
    }
}

struct Canvas {
    style: Style,
    lines: Vec<String>,
}

impl Canvas {
    fn new(style: Style) -> Self {
        Self {
            style,
            lines: Vec::new(),
        }
    }

    fn line(&mut self, line: impl Into<String>) {
        self.lines.push(line.into());
    }

    fn paint(&self, paint: Paint, text: &str) -> String {
        self.style.paint(paint, text)
    }

    fn symbol(&self, symbol: Symbol) -> &'static str {
        self.style.symbol(symbol)
    }
}

fn draw(render: impl FnOnce(&mut Canvas)) {
    let mut canvas = Canvas::new(console::style());
    render(&mut canvas);
    for line in canvas.lines {
        console::say(&line);
    }
}

pub fn start(check: bool, confirm: bool) {
    draw(|canvas| {
        if check {
            canvas.line("check mode: hosts are read, nothing is changed");
        } else if confirm {
            canvas.line("checking first: nothing is changed until you confirm");
        }
    });
}

pub fn unreachable(error: &str) {
    draw(|canvas| canvas.line(format!("unreachable: {error}")));
}

pub fn connected(reached: usize, total: usize, elapsed: Duration) {
    draw(|canvas| {
        canvas.line(format!(
            "connected to {reached} of {total} hosts in {}",
            console::seconds(elapsed)
        ));
    });
}

pub fn play(name: &str) {
    draw(|canvas| {
        let line = format!(
            "\n{} {}",
            canvas.paint(Paint::Dim, "play"),
            canvas.paint(Paint::Bold, name)
        );
        canvas.line(line);
    });
}

pub fn blocked(hosts: &[(String, &str)]) {
    draw(|canvas| {
        for (host, needed) in hosts {
            let line = format!(
                "  {host}  {}",
                canvas.paint(
                    Paint::Dim,
                    &format!("left out: it did not finish `{needed}`, which this play needs")
                )
            );
            canvas.line(line);
        }
    });
}

pub fn batch(number: usize, total: usize, hosts: &[&str]) {
    draw(|canvas| {
        let line = format!(
            "{} {}",
            canvas.paint(Paint::Dim, &format!("batch {number} of {total}:")),
            hosts.join(", ")
        );
        canvas.line(line);
    });
}

pub fn halted(hosts: usize) {
    if hosts == 0 {
        return;
    }
    draw(|canvas| {
        let line = format!(
            "\n{}",
            canvas.paint(
                Paint::Failed,
                &if hosts == 1 {
                    "stopping: a host failed, so the other host does not go on".to_owned()
                } else {
                    format!("stopping: a host failed, so the {hosts} other hosts do not go on")
                }
            )
        );
        canvas.line(line);
    });
}

pub fn facts(count: usize, elapsed: Duration, lost: &[(String, String)], width: usize) {
    let verbose = console::verbosity() > 0;
    draw(|canvas| {
        if verbose {
            canvas.line(format!(
                "facts from {count} host{} in {}",
                if count == 1 { "" } else { "s" },
                console::seconds(elapsed)
            ));
        }
        for (host, message) in lost {
            canvas.line(format!("  {host:width$}  unreachable: {message}"));
        }
    });
}

pub fn earlier(entries: &[Earlier], problems: &[(String, String)], width: usize) {
    draw(|canvas| render_earlier(canvas, entries, problems, width));
}

fn render_earlier(
    canvas: &mut Canvas,
    entries: &[Earlier],
    problems: &[(String, String)],
    width: usize,
) {
    if entries.is_empty() && problems.is_empty() {
        return;
    }
    canvas.line("\nhandlers notified by earlier runs that did not finish");
    for entry in entries {
        let fate = match entry.fate {
            Fate::Runs => "",
            Fate::Forgotten { check: true } => ", which no longer exists; it would be forgotten",
            Fate::Forgotten { check: false } => ", which no longer exists; forgotten",
            Fate::Stays => ", which this run does not include; it stays pending",
        };
        canvas.line(format!(
            "  {:width$}  since {}: handler {}{fate}",
            entry.host,
            utc(entry.notified),
            notice(&entry.handler)
        ));
    }
    for (host, message) in problems {
        canvas.line(format!(
            "  {host:width$}  could not forget the pending handlers: {message}"
        ));
    }
}

fn title(step: &Step) -> String {
    let name = step
        .handler
        .as_ref()
        .map_or(step.title.as_str(), |info| info.name.as_str());
    match &step.role {
        Some(role) => format!("{role} {} {name}", console::style().symbol(Symbol::Role)),
        None => name.to_owned(),
    }
}

pub fn progress(step: &Step, count: usize, total: usize) {
    console::progress(&title(step), count, total);
}

pub struct Try<'a> {
    pub step: &'a Step,
    pub host: &'a str,
    pub width: usize,
    pub attempt: usize,
    pub tries: usize,
}

pub fn retry(at: &Try<'_>, unmet: &Unmet, before: Option<&Unmet>) {
    draw(|canvas| {
        let Try {
            host,
            width,
            attempt,
            tries,
            ..
        } = *at;
        let start = format!(
            "  {host:width$}  {}",
            canvas.paint(
                Paint::Dim,
                &format!("{}, try {attempt} of {tries}:", title(at.step))
            )
        );
        if before == Some(unmet) {
            canvas.line(format!("{start} {}", canvas.paint(Paint::Dim, "unchanged")));
            return;
        }
        match unmet {
            Unmet::Still(condition, seen) => {
                let said = parts::text(canvas, &condition.text(" is false"));
                canvas.line(format!("{start} {said}"));
                for found in seen {
                    canvas.line(format!("    {} = {}", found.path, found.shown()));
                }
            }
            Unmet::Error(_) => {
                let said = parts::text(canvas, &unmet.text());
                canvas.line(format!("{start} {said}"));
            }
        }
    });
}

pub fn idle() {
    console::idle();
}

pub fn task(task: &Task<'_>, reports: &[Report]) {
    let view = task::View::from(console::verbosity());
    draw(|canvas| task::render(canvas, task, reports, view));
}

pub fn summary(elapsed: Duration, check: bool, finished: &[Finished]) {
    draw(|canvas| render_summary(canvas, elapsed, check, finished));
}

fn render_summary(canvas: &mut Canvas, elapsed: Duration, check: bool, finished: &[Finished]) {
    canvas.line(format!(
        "\ndone in {}{}",
        console::seconds(elapsed),
        if check { " (check mode)" } else { "" }
    ));
    let width = finished
        .iter()
        .map(|host| host.host.chars().count())
        .max()
        .unwrap_or(0);
    for host in finished {
        let name = canvas.paint(Paint::Bold, &format!("{:width$}", host.host));
        let state = match &host.ending {
            Ending::Done(tally) => tallied(canvas, tally),
            Ending::Unreachable => canvas.paint(Paint::Failed, "unreachable"),
            Ending::LeftOut => canvas.paint(Paint::Failed, "left out: it did not pass the check"),
            Ending::Halted(tally) => format!(
                "{}  {}",
                tallied(canvas, tally),
                canvas.paint(Paint::Failed, "stopped after another host failed")
            ),
            Ending::NotClosed(error) => {
                canvas.paint(Paint::Failed, &format!("closing failed: {error}"))
            }
        };
        canvas.line(format!("  {name}  {state}"));
    }
}

fn tallied(canvas: &Canvas, tally: &Tally) -> String {
    let count = |word: &str, number: usize, tone: Paint| {
        let text = format!("{word} {number}");
        if number > 0 {
            canvas.paint(tone, &text)
        } else {
            text
        }
    };
    let mut line = [
        count("ok", tally.ok, Paint::Ok),
        count("changed", tally.changed, Paint::Changed),
        count("skipped", tally.skipped, Paint::Dim),
        count("failed", tally.failed, Paint::Failed),
    ]
    .join("  ");
    for (word, number, tone) in [
        ("ignored", tally.ignored, Paint::Changed),
        ("rescued", tally.rescued, Paint::Changed),
        ("unknown", tally.unknown, Paint::Unknown),
    ] {
        if number > 0 {
            line.push_str("  ");
            line.push_str(&count(word, number, tone));
        }
    }
    line
}

pub fn confirm(ready: &[&str], left_out: usize) -> bool {
    let mut question = match ready {
        [only] => format!("\napply the changes to {only}?"),
        _ => format!("\napply the changes to {} hosts?", ready.len()),
    };
    if left_out > 0 {
        question.push_str(&format!(
            " {left_out} host{} that did not pass the check {} left out.",
            if left_out == 1 { "" } else { "s" },
            if left_out == 1 { "is" } else { "are" }
        ));
    }
    console::ask(&question)
}

pub enum Answer {
    Run,
    Skip,
    All,
}

pub fn ask_step(step: &Step) -> Answer {
    match console::reply(&format!(
        "run {}? [y]es, [n]o, [c]ontinue without asking",
        title(step)
    ))
    .as_str()
    {
        "y" | "yes" => Answer::Run,
        "c" | "continue" => Answer::All,
        _ => Answer::Skip,
    }
}

pub fn nothing_to_change() {
    draw(|canvas| canvas.line("\nnothing to change"));
}

pub fn nothing_changed() {
    draw(|canvas| canvas.line("nothing was changed"));
}

fn notice(notice: &Notice) -> String {
    match notice.scope.split_once('/') {
        Some(("role", role)) => format!("{role}.{}", notice.name),
        Some((_, file)) => format!("{} ({file})", notice.name),
        None => notice.name.clone(),
    }
}

fn utc(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let era = (days + 719_468).div_euclid(146_097);
    let day_of_era = days + 719_468 - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        rest / 3600,
        rest % 3600 / 60
    )
}
