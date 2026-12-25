#![cfg(test)]

use std::fs;
use std::path::{Path, PathBuf};

use ember_inventory::{Error, Inventory};
use ember_model::Node;

fn fixture() -> Inventory {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/site/hosts.yml");
    Inventory::load(&path).unwrap()
}

fn files(layers: &[Node]) -> Vec<String> {
    layers
        .iter()
        .map(|node| node.origin.file.to_string())
        .collect()
}

fn write(dir: &Path, files: &[(&str, &str)]) -> PathBuf {
    for (name, text) in files {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    dir.join("hosts.yml")
}

fn load_err(files: &[(&str, &str)]) -> Error {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), files);
    Inventory::load(&path).unwrap_err()
}

fn layers_err(files: &[(&str, &str)], host: &str) -> Error {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), files);
    Inventory::load(&path).unwrap().layers(host).unwrap_err()
}

#[test]
fn hosts_are_listed_in_file_order() {
    assert_eq!(
        fixture().hosts().collect::<Vec<_>>(),
        ["web1.example.com", "app.example.com"]
    );
}

#[test]
fn groups_are_ordered_by_depth_then_name() {
    let inventory = fixture();
    assert_eq!(
        inventory.groups_of("web1.example.com"),
        ["all", "prod", "web"]
    );
    assert_eq!(
        inventory.groups_of("app.example.com"),
        ["all", "blog", "shop"]
    );
}

#[test]
fn layers_go_from_all_to_the_host() {
    let layers = fixture().layers("web1.example.com").unwrap();
    assert_eq!(
        files(&layers),
        [
            "hosts.yml",
            "group_vars/all/10-base.yml",
            "group_vars/all/20-more.yaml",
            "hosts.yml",
            "group_vars/prod.yaml",
            "group_vars/web.yml",
            "hosts.yml",
            "host_vars/web1.example.com.yml",
        ]
    );
}

#[test]
fn a_host_in_two_groups_gets_both() {
    let layers = fixture().layers("app.example.com").unwrap();
    assert_eq!(
        files(&layers),
        [
            "hosts.yml",
            "group_vars/all/10-base.yml",
            "group_vars/all/20-more.yaml",
            "group_vars/blog.yml",
            "group_vars/shop.yml",
        ]
    );
}

#[test]
fn group_relations_are_recorded() {
    let inventory = fixture();
    let prod = inventory.group("prod").unwrap();
    assert_eq!(prod.parents, ["all"]);
    assert_eq!(prod.children, ["web"]);
    assert_eq!(inventory.group("web").unwrap().hosts, ["web1.example.com"]);
    assert_eq!(
        inventory.host("app.example.com").unwrap().groups,
        ["blog", "shop"]
    );
}

#[test]
fn unknown_host_is_an_error() {
    assert_eq!(
        fixture().layers("nope").unwrap_err().message,
        "host `nope` is not in the inventory"
    );
}

#[test]
fn top_level_groups_become_children_of_all() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), &[("hosts.yml", "web:\n  hosts:\n    w1:\n")]);
    let inventory = Inventory::load(&path).unwrap();
    assert_eq!(inventory.groups_of("w1"), ["all", "web"]);
}

#[test]
fn unknown_group_keys_are_rejected() {
    let error = load_err(&[("hosts.yml", "all:\n  host:\n    w1:\n")]);
    assert_eq!(error.message, "unknown key `host` in group `all`");
    assert_eq!(error.origin.to_string(), "hosts.yml:3:5");
}

#[test]
fn host_ranges_are_rejected() {
    let error = load_err(&[("hosts.yml", "all:\n  hosts:\n    web[01:10]:\n")]);
    assert_eq!(
        error.hint.as_deref(),
        Some("host ranges such as web[01:10] are not supported")
    );
}

#[test]
fn group_cycles_are_rejected() {
    let error = load_err(&[(
        "hosts.yml",
        "a:\n  children:\n    b:\n      children:\n        a:\n",
    )]);
    assert!(
        error.message.starts_with("groups contain each other"),
        "{error}"
    );
}

#[test]
fn vars_defined_twice_are_rejected() {
    let error = layers_err(
        &[
            ("hosts.yml", "web:\n  hosts:\n    w1:\n"),
            ("group_vars/web.yml", "a: 1\n"),
            ("group_vars/web/main.yml", "a: 2\n"),
        ],
        "w1",
    );
    assert_eq!(error.message, "variables for `web` are defined twice");
    assert_eq!(&*error.origin.file, "group_vars/web");
}

#[test]
fn other_files_in_a_vars_directory_are_rejected() {
    let error = layers_err(
        &[
            ("hosts.yml", "web:\n  hosts:\n    w1:\n"),
            ("group_vars/web/main.json", "{}"),
        ],
        "w1",
    );
    assert_eq!(error.message, "variable files must end in .yml or .yaml");
}

#[test]
fn yaml_errors_in_vars_files_name_the_file() {
    let error = layers_err(
        &[
            ("hosts.yml", "web:\n  hosts:\n    w1:\n"),
            ("host_vars/w1.yml", "mode: 0644\n"),
        ],
        "w1",
    );
    assert_eq!(error.origin.to_string(), "host_vars/w1.yml:1:7");
}

#[test]
fn patterns_match_groups_with_children_hosts_and_all() {
    let inventory = fixture();
    let all = ["web1.example.com", "app.example.com"];
    assert_eq!(inventory.matching(&["all".into()]), all);
    assert_eq!(inventory.matching(&["prod".into()]), ["web1.example.com"]);
    assert_eq!(
        inventory.matching(&["shop".into(), "web1.example.com".into()]),
        all
    );
    assert!(inventory.matching(&["unknown".into()]).is_empty());
}

#[test]
fn patterns_exclude_with_a_bang_and_intersect_with_an_ampersand() {
    let inventory = fixture();
    let patterns = |list: &[&str]| {
        list.iter()
            .map(|item| (*item).to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        inventory.matching(&patterns(&["all", "!prod"])),
        ["app.example.com"]
    );
    assert_eq!(
        inventory.matching(&patterns(&["!prod"])),
        ["app.example.com"]
    );
    assert_eq!(
        inventory.matching(&patterns(&["all", "&prod"])),
        ["web1.example.com"]
    );
    assert!(
        inventory
            .matching(&patterns(&["prod", "&unknown"]))
            .is_empty()
    );
}

#[test]
fn stars_match_host_and_group_names_and_unknown_names_are_listed() {
    let inventory = fixture();
    let patterns = |list: &[&str]| {
        list.iter()
            .map(|item| (*item).to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        inventory.matching(&patterns(&["web*"])),
        ["web1.example.com"]
    );
    assert_eq!(
        inventory.matching(&patterns(&["*.example.com", "!pro*"])),
        ["app.example.com"]
    );
    assert_eq!(inventory.matching(&patterns(&["*"])).len(), 2);
    assert!(
        inventory
            .unknown(&patterns(&["web*", "!prod", "all"]))
            .is_empty()
    );
    assert_eq!(
        inventory.unknown(&patterns(&["all", "!prdo", "nothing*"])),
        [("prdo", Some("prod")), ("nothing*", None)]
    );
}
