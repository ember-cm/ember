use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ember_model::Origin;
use ember_protocol::{Change, Notice, Text};

use super::task::View;
use super::{Canvas, Task, render_earlier, render_summary, utc};
use crate::console::Style;
use crate::report::{
    Changes, Condition, Diff, Earlier, Ending, Entry, Failure, Fate, Finished, Label, Outcome,
    Report, Said, Skip, Status, Tally,
};

const PLAIN: Style = Style {
    color: false,
    unicode: true,
};

const COLOUR: Style = Style {
    color: true,
    unicode: true,
};

fn origin() -> Origin {
    Origin {
        file: Arc::from("tasks.yml"),
        line: 3,
        column: 3,
    }
}

fn step<'a>(origin: &'a Origin, role: Option<&'a str>) -> Task<'a> {
    Task {
        title: "copy the config",
        role,
        handler: None,
        origin,
        root: Path::new("/nonexistent"),
        ignore_errors: false,
        secret: false,
        width: 3,
        single: true,
    }
}

fn report(entries: Vec<Entry>) -> Report {
    let status = if entries
        .iter()
        .any(|entry| entry.outcome.status() == Status::Failed)
    {
        Status::Failed
    } else if entries
        .iter()
        .any(|entry| entry.outcome.status() == Status::Changed)
    {
        Status::Changed
    } else if entries
        .iter()
        .all(|entry| entry.outcome.status() == Status::Skipped)
    {
        Status::Skipped
    } else {
        Status::Ok
    };
    Report {
        host: "one".to_owned(),
        name: "copy the config".to_owned(),
        status,
        entries,
        problems: Vec::new(),
        lost: None,
        elapsed: Duration::ZERO,
        sources: Vec::new(),
    }
}

fn changed(changes: Vec<Change>) -> Entry {
    let mut entry = Entry::new(Outcome::Changed);
    entry.changes = Changes::Listed(changes);
    entry
}

fn lines(style: Style, task: &Task<'_>, reports: &[Report], verbose: bool) -> Vec<String> {
    viewed(
        style,
        task,
        reports,
        if verbose {
            View::Verbose
        } else {
            View::Compact
        },
    )
}

fn viewed(style: Style, task: &Task<'_>, reports: &[Report], view: View) -> Vec<String> {
    let mut canvas = Canvas::new(style);
    super::task::render(&mut canvas, task, reports, view);
    canvas.lines
}

#[test]
fn an_unchanged_task_takes_one_line() {
    let origin = origin();
    let task = step(&origin, Some("app"));
    let reports = [report(vec![Entry::new(Outcome::Ok(None))])];
    assert_eq!(
        lines(PLAIN, &task, &reports, false),
        ["✓ app › copy the config  tasks.yml:3"]
    );
    assert_eq!(
        lines(COLOUR, &task, &reports, false),
        ["\x1b[32m✓\x1b[0m \x1b[34mapp ›\x1b[0m copy the config  \x1b[2mtasks.yml:3\x1b[0m"]
    );
}

#[test]
fn a_skipped_task_names_the_condition() {
    let origin = origin();
    let task = step(&origin, None);
    let skip = Skip::Condition(Condition::Expression("ready".to_owned()));
    let reports = [report(vec![Entry::new(Outcome::Skipped(skip))])];
    assert_eq!(
        lines(PLAIN, &task, &reports, false),
        ["· copy the config  tasks.yml:3  skipped: `ready` is false"]
    );
}

#[test]
fn a_condition_written_over_several_lines_shows_on_one() {
    let origin = origin();
    let task = step(&origin, None);
    let skip = Skip::Condition(Condition::expression("a.changed or\n  b.changed\n"));
    let reports = [report(vec![Entry::new(Outcome::Skipped(skip))])];
    assert_eq!(
        lines(PLAIN, &task, &reports, false),
        ["· copy the config  tasks.yml:3  skipped: `a.changed or b.changed` is false"]
    );
}

#[test]
fn changes_are_listed_up_to_a_limit_without_repeats() {
    let origin = origin();
    let task = step(&origin, None);
    let mut entries: Vec<Entry> = (0..7)
        .map(|index| {
            changed(vec![Change::add(
                "create",
                Text::new().path(format!("/srv/{index}")),
            )])
        })
        .collect();
    entries.push(changed(vec![Change::add(
        "create",
        Text::new().path("/srv/0"),
    )]));
    let reports = [report(entries)];
    assert_eq!(
        lines(PLAIN, &task, &reports, false),
        [
            "~ copy the config  tasks.yml:3",
            "    + create /srv/0",
            "    + create /srv/1",
            "    + create /srv/2",
            "    + create /srv/3",
            "    + create /srv/4",
            "    … 2 more (-v shows all)",
        ]
    );
}

#[test]
fn change_lines_colour_the_verb_by_effect_and_bold_the_names() {
    let origin = origin();
    let task = step(&origin, None);
    let reports = [report(vec![changed(vec![
        Change::update("upgrade", Text::new().name("nginx").detail("1 -> 2")),
        Change::remove("remove", Text::new().path("/tmp/x")),
    ])])];
    let shown = lines(COLOUR, &task, &reports, false);
    assert_eq!(
        shown.get(1).map(String::as_str),
        Some("    \x1b[33m~ upgrade\x1b[0m \x1b[1mnginx\x1b[0m \x1b[2m(1 -> 2)\x1b[0m")
    );
    assert_eq!(
        shown.get(2).map(String::as_str),
        Some("    \x1b[31m- remove\x1b[0m \x1b[1m/tmp/x\x1b[0m")
    );
    assert_eq!(
        lines(PLAIN, &task, &reports, false)
            .get(1)
            .map(String::as_str),
        Some("    ~ upgrade `nginx` (1 -> 2)")
    );
}

#[test]
fn secret_changes_and_diffs_stay_hidden() {
    let origin = origin();
    let task = step(&origin, None);
    let mut entry = changed(Vec::new());
    entry.changes = Changes::Hidden;
    entry.diff = Some(Diff::Hidden);
    let reports = [report(vec![entry])];
    assert_eq!(
        lines(PLAIN, &task, &reports, false),
        [
            "~ copy the config  tasks.yml:3",
            "    content hidden because it contains secrets",
            "    details hidden because they contain secrets",
        ]
    );
}

#[test]
fn a_diff_marks_its_lines_and_counts_what_was_cut() {
    let origin = origin();
    let task = step(&origin, None);
    let mut entry = changed(vec![Change::update("replace", Text::new().path("/etc/x"))]);
    entry.diff = Some(Diff::Lines {
        lines: vec!["@@ -1 +1 @@".to_owned(), "-a".to_owned(), "+b".to_owned()],
        more: 4,
    });
    let reports = [report(vec![entry])];
    assert_eq!(
        lines(COLOUR, &task, &reports, false),
        [
            "\x1b[33m~\x1b[0m copy the config  \x1b[2mtasks.yml:3\x1b[0m",
            "    \x1b[33m~ replace\x1b[0m \x1b[1m/etc/x\x1b[0m",
            "    \x1b[36m@@ -1 +1 @@\x1b[0m",
            "    \x1b[31m-a\x1b[0m",
            "    \x1b[32m+b\x1b[0m",
            "    … 4 more lines",
        ]
    );
}

#[test]
fn a_failure_shows_the_exit_code_and_the_end_of_the_output() {
    let origin = origin();
    let task = step(&origin, None);
    let mut entry = Entry::new(Outcome::Failed(Failure::Exit {
        code: 2,
        message: None,
    }));
    entry.output = Some((1..=22).map(|line| format!("line {line}\n")).collect());
    let reports = [report(vec![entry])];
    let shown = lines(PLAIN, &task, &reports, false);
    assert_eq!(
        shown.get(..4),
        Some(
            &[
                "✗ copy the config  tasks.yml:3".to_owned(),
                "    failed with exit code 2".to_owned(),
                "    | … 2 earlier lines (-vv shows all)".to_owned(),
                "    | line 3".to_owned(),
            ][..]
        )
    );
    assert_eq!(shown.last().map(String::as_str), Some("    | line 22"));
    assert_eq!(
        lines(COLOUR, &task, &reports, false)
            .get(1)
            .map(String::as_str),
        Some("    \x1b[1;31mfailed with exit code 2\x1b[0m")
    );
}

#[test]
fn a_secret_task_hides_its_output_and_reason() {
    let origin = origin();
    let mut task = step(&origin, None);
    task.secret = true;
    let mut entry = Entry::new(Outcome::Failed(Failure::Error("token abc".to_owned())));
    entry.output = Some("token abc".to_owned());
    let reports = [report(vec![entry])];
    assert_eq!(
        lines(PLAIN, &task, &reports, false),
        [
            "✗ copy the config  tasks.yml:3",
            "    failed: the reason is hidden because the task is secret",
            "    output hidden because the task is secret",
            "      ╭─ tasks.yml:3",
            "      ╰─",
        ]
    );
}

#[test]
fn a_check_mode_guess_is_unknown() {
    let origin = origin();
    let task = step(&origin, None);
    let skip = Skip::Unknown(Text::from("commands do not run in check mode"));
    let reports = [report(vec![Entry::new(Outcome::Skipped(skip))])];
    assert_eq!(
        lines(COLOUR, &task, &reports, false),
        [
            "\x1b[36m?\x1b[0m copy the config  \x1b[2mtasks.yml:3\x1b[0m",
            "    \x1b[36mcommands do not run in check mode\x1b[0m",
        ]
    );
}

#[test]
fn the_verbose_view_lists_every_item_with_its_label() {
    let origin = origin();
    let task = step(&origin, None);
    let mut first = Entry::new(Outcome::Ok(None));
    first.label = Some(Label::Shown("a".repeat(70)));
    let mut second = changed(vec![Change::add("create", Text::new().path("/b"))]);
    second.label = Some(Label::Hidden);
    second.attempts = 3;
    let mut third = Entry::new(Outcome::Ok(None));
    third.label = Some(Label::Shown(String::new()));
    third.changes = Changes::Listed(vec![Change::update(
        "update",
        Text::new().plain("the lists"),
    )]);
    let reports = [report(vec![first, second, third])];
    assert_eq!(
        lines(PLAIN, &task, &reports, true),
        [
            "task copy the config  (tasks.yml:3:3)  0.0 s",
            &format!("  one  ok  ({}…)", "a".repeat(60)),
            "  one  changed after 3 attempts  (hidden)",
            "    + create /b",
            "  one  ok  ('')",
        ]
    );
}

#[test]
fn command_output_shows_from_the_verbose_view_and_in_full_with_vv() {
    let origin = origin();
    let task = step(&origin, None);
    let mut entry = Entry::new(Outcome::Ok(None));
    entry.output = Some((1..=25).map(|line| format!("line {line}\n")).collect());
    let reports = [report(vec![entry])];
    assert_eq!(lines(PLAIN, &task, &reports, false).len(), 1);
    let verbose = viewed(PLAIN, &task, &reports, View::Verbose);
    assert_eq!(
        verbose.get(2).map(String::as_str),
        Some("    | … 5 earlier lines (-vv shows all)")
    );
    assert_eq!(verbose.len(), 23);
    let everything = viewed(PLAIN, &task, &reports, View::Everything);
    assert_eq!(everything.get(2).map(String::as_str), Some("    | line 1"));
    assert_eq!(everything.len(), 27);
}

#[test]
fn debug_messages_show_in_both_views_unless_secret() {
    let origin = origin();
    let task = step(&origin, None);
    let reports = [report(vec![
        Entry::new(Outcome::Ok(Some(Said::Shown("hello".to_owned())))),
        Entry::new(Outcome::Ok(Some(Said::Hidden))),
    ])];
    assert_eq!(
        lines(PLAIN, &task, &reports, false),
        [
            "• copy the config  tasks.yml:3",
            "    hello",
            "    hidden because it contains secrets",
        ]
    );
    assert_eq!(
        lines(PLAIN, &task, &reports, true).get(1..),
        Some(
            &[
                "  one  ok: hello".to_owned(),
                "  one  ok: hidden because it contains secrets".to_owned(),
            ][..]
        )
    );
}

#[test]
fn the_summary_counts_per_host() {
    let mut canvas = Canvas::new(PLAIN);
    let tally = Tally {
        ok: 3,
        changed: 1,
        unknown: 2,
        ..Tally::default()
    };
    render_summary(
        &mut canvas,
        Duration::from_millis(1500),
        true,
        &[
            Finished {
                host: "one".to_owned(),
                ending: Ending::Done(tally),
            },
            Finished {
                host: "three".to_owned(),
                ending: Ending::Unreachable,
            },
        ],
    );
    assert_eq!(
        canvas.lines,
        [
            "\ndone in 1.5 s (check mode)",
            "  one    ok 3  changed 1  skipped 0  failed 0  unknown 2",
            "  three  unreachable",
        ]
    );
}

#[test]
fn times_are_shown_in_utc() {
    assert_eq!(utc(0), "1970-01-01 00:00 UTC");
    assert_eq!(utc(951_782_400), "2000-02-29 00:00 UTC");
    assert_eq!(utc(1_798_000_000), "2026-12-23 04:26 UTC");
}

#[test]
fn ascii_symbols_replace_unicode() {
    let origin = origin();
    let task = step(&origin, Some("app"));
    let reports = [report(vec![Entry::new(Outcome::Ok(None))])];
    let ascii = Style {
        color: false,
        unicode: false,
    };
    assert_eq!(
        lines(ascii, &task, &reports, false),
        ["v app > copy the config  tasks.yml:3"]
    );
}

#[test]
fn earlier_handlers_say_what_happens_to_them() {
    let earlier = |name: &str, scope: &str, fate: Fate| Earlier {
        host: "one".to_owned(),
        notified: 0,
        handler: Notice {
            scope: scope.to_owned(),
            name: name.to_owned(),
        },
        fate,
    };
    let mut canvas = Canvas::new(PLAIN);
    render_earlier(
        &mut canvas,
        &[
            earlier("restart nginx", "role/web", Fate::Runs),
            earlier("reload", "play/site.yml", Fate::Forgotten { check: true }),
            earlier("flush", "role/db", Fate::Stays),
        ],
        &[("two".to_owned(), "lost".to_owned())],
        3,
    );
    assert_eq!(
        canvas.lines,
        [
            "\nhandlers notified by earlier runs that did not finish",
            "  one  since 1970-01-01 00:00 UTC: handler web.restart nginx",
            "  one  since 1970-01-01 00:00 UTC: handler reload (site.yml), which no longer exists; it would be forgotten",
            "  one  since 1970-01-01 00:00 UTC: handler db.flush, which this run does not include; it stays pending",
            "  two  could not forget the pending handlers: lost",
        ]
    );
}

#[test]
fn messages_over_several_lines_keep_their_indent() {
    let origin = origin();
    let task = step(&origin, None);
    let failed = Entry::new(Outcome::Failed(Failure::Error(
        "`mount` failed: permission denied.\nsee dmesg".to_owned(),
    )));
    let said = Entry::new(Outcome::Ok(Some(Said::Shown("one\ntwo".to_owned()))));
    let reports = [report(vec![said, failed])];
    assert_eq!(
        lines(PLAIN, &task, &reports, false).get(1..5),
        Some(
            &[
                "    one".to_owned(),
                "    two".to_owned(),
                "    failed: `mount` failed: permission denied.".to_owned(),
                "    see dmesg".to_owned(),
            ][..]
        )
    );
    assert_eq!(
        lines(PLAIN, &task, &reports, true).get(1..5),
        Some(
            &[
                "  one  ok: one".to_owned(),
                "    two".to_owned(),
                "  one  failed: `mount` failed: permission denied.".to_owned(),
                "    see dmesg".to_owned(),
            ][..]
        )
    );
}
