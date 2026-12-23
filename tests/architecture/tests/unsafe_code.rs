#![cfg(test)]

mod common;

use common::{files, workspace};

const UNSAFE_OWNER: &str = "crates/ember-wasm/src/load.rs";

fn unsafe_uses(text: &str) -> usize {
    ["unsafe {", "unsafe fn", "unsafe impl", "unsafe extern"]
        .iter()
        .map(|form| text.matches(form).count())
        .sum()
}

#[test]
fn unsafe_code_lives_in_one_file() {
    let found: Vec<String> = files()
        .into_iter()
        .filter(|(path, text)| path != UNSAFE_OWNER && unsafe_uses(text) > 0)
        .map(|(path, _)| path)
        .collect();
    assert!(found.is_empty(), "unsafe outside {UNSAFE_OWNER}: {found:?}");
    let owner = files()
        .into_iter()
        .find(|(path, _)| path == UNSAFE_OWNER)
        .map(|(_, text)| text)
        .unwrap_or_default();
    assert_eq!(
        unsafe_uses(&owner),
        1,
        "{UNSAFE_OWNER} has one unsafe block"
    );
}

fn section(text: &str, header: &str) -> String {
    text.split_once(header)
        .map(|(_, rest)| {
            rest.split("\n[")
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned()
        })
        .unwrap_or_default()
}

#[test]
fn only_the_module_runtime_relaxes_the_workspace_lints() {
    let root = workspace();
    let Ok(crates) = std::fs::read_dir(root.join("crates")) else {
        panic!("no crates directory under {}", root.display());
    };
    for entry in crates.flatten() {
        let manifest = std::fs::read_to_string(entry.path().join("Cargo.toml")).unwrap_or_default();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "ember-wasm" {
            let workspace = std::fs::read_to_string(root.join("Cargo.toml")).unwrap_or_default();
            assert_eq!(
                section(&manifest, "[lints.rust]"),
                section(&workspace, "[workspace.lints.rust]").replace("forbid", "deny"),
                "ember-wasm keeps the workspace's rust lints, only denying unsafe code"
            );
            assert_eq!(
                section(&manifest, "[lints.clippy]"),
                section(&workspace, "[workspace.lints.clippy]"),
                "ember-wasm keeps the workspace's clippy lints"
            );
        } else {
            assert!(
                manifest.contains("[lints]\nworkspace = true"),
                "{name} uses the workspace lints"
            );
        }
    }
}
