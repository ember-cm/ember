#![cfg(test)]

use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

use serde_json::Value;

const LAYERS: &[(&str, &[&str])] = &[
    ("ember-model", &[]),
    ("ember-yaml", &["ember-model"]),
    ("ember-vars", &["ember-model", "ember-yaml"]),
    ("ember-inventory", &["ember-model", "ember-yaml"]),
    ("ember-playbook", &["ember-model", "ember-yaml"]),
    ("ember-template", &["ember-model", "ember-yaml"]),
    ("ember-protocol", &["ember-model"]),
    (
        "ember-package",
        &["ember-model", "ember-yaml", "ember-protocol"],
    ),
    (
        "ember-modules",
        &["ember-model", "ember-yaml", "ember-protocol"],
    ),
    ("ember-wasm", &["ember-protocol", "ember-modules"]),
    (
        "ember-agent",
        &[
            "ember-model",
            "ember-protocol",
            "ember-modules",
            "ember-wasm",
        ],
    ),
    (
        "ember",
        &[
            "ember-model",
            "ember-yaml",
            "ember-vars",
            "ember-inventory",
            "ember-playbook",
            "ember-template",
            "ember-protocol",
            "ember-modules",
            "ember-package",
            "ember-wasm",
        ],
    ),
];

const TOOLING: &[&str] = &["architecture"];

fn workspace_dependencies() -> BTreeMap<String, BTreeSet<String>> {
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo metadata runs");
    assert!(
        output.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: Value = serde_json::from_slice(&output.stdout).expect("valid metadata");
    let packages = metadata["packages"].as_array().expect("packages array");
    let members: BTreeSet<String> = packages
        .iter()
        .map(|p| p["name"].as_str().expect("package name").to_owned())
        .collect();
    packages
        .iter()
        .map(|p| {
            let name = p["name"].as_str().expect("package name").to_owned();
            let deps = p["dependencies"]
                .as_array()
                .expect("dependencies array")
                .iter()
                .map(|d| d["name"].as_str().expect("dependency name").to_owned())
                .filter(|d| members.contains(d))
                .collect();
            (name, deps)
        })
        .collect()
}

#[test]
fn every_crate_is_in_the_layer_table() {
    let known: BTreeSet<&str> = LAYERS
        .iter()
        .map(|(name, _)| *name)
        .chain(TOOLING.iter().copied())
        .collect();
    let unknown: Vec<String> = workspace_dependencies()
        .into_keys()
        .filter(|name| !known.contains(name.as_str()))
        .collect();
    assert!(
        unknown.is_empty(),
        "crates missing from LAYERS: {unknown:?}"
    );
}

#[test]
fn crates_depend_only_on_allowed_layers() {
    let allowed: BTreeMap<&str, &[&str]> = LAYERS.iter().copied().collect();
    let mut violations = Vec::new();
    for (name, deps) in workspace_dependencies() {
        let Some(permitted) = allowed.get(name.as_str()) else {
            continue;
        };
        for dep in deps {
            if !permitted.contains(&dep.as_str()) {
                violations.push(format!("{name} -> {dep}"));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "forbidden dependencies: {violations:?}"
    );
}

#[test]
fn tooling_is_not_a_dependency() {
    let used: Vec<String> = workspace_dependencies()
        .into_iter()
        .filter(|(_, deps)| TOOLING.iter().any(|t| deps.contains(*t)))
        .map(|(name, _)| name)
        .collect();
    assert!(
        used.is_empty(),
        "crates depending on test tooling: {used:?}"
    );
}
