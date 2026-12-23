#![cfg(test)]

mod common;

use common::files;

const TERMINAL: &[&str] = &[
    "io::stdin",
    "io::stdout",
    "io::stderr",
    "print!",
    "println!",
];

const TERMINAL_OWNERS: &[&str] = &[
    "crates/ember/src/console.rs",
    "crates/ember/src/main.rs",
    "crates/ember-agent/src/main.rs",
];

const CONSOLE_USERS: &[&str] = &[
    "crates/ember/src/console.rs",
    "crates/ember/src/main.rs",
    "crates/ember/src/show/",
];

fn allowed(path: &str, owners: &[&str]) -> bool {
    owners.iter().any(|owner| path.starts_with(owner))
}

#[test]
fn only_the_console_and_the_entry_points_touch_the_terminal() {
    let mut wrong = Vec::new();
    for (path, text) in files() {
        if allowed(&path, TERMINAL_OWNERS) {
            continue;
        }
        for pattern in TERMINAL {
            if text.contains(pattern) {
                wrong.push(format!("{path} uses {pattern}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "terminal access outside the console:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn only_show_draws_on_the_console() {
    let mut wrong = Vec::new();
    for (path, text) in files() {
        if path.starts_with("crates/ember/src/")
            && !allowed(&path, CONSOLE_USERS)
            && text.contains("console::")
        {
            wrong.push(path);
        }
    }
    assert!(
        wrong.is_empty(),
        "these files use the console instead of show:\n{}",
        wrong.join("\n")
    );
}
