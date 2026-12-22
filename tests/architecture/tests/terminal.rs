#![cfg(test)]

use std::path::{Path, PathBuf};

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

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

fn files() -> Vec<(String, String)> {
    let root = workspace();
    let mut found = Vec::new();
    let Ok(crates) = std::fs::read_dir(root.join("crates")) else {
        panic!("no crates directory under {}", root.display());
    };
    for entry in crates.flatten() {
        sources(&entry.path().join("src"), &mut found);
    }
    assert!(!found.is_empty(), "no sources found");
    found
        .into_iter()
        .map(|path| {
            let relative = path
                .strip_prefix(&root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            (relative, text)
        })
        .collect()
}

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
