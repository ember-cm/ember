#![cfg(test)]

use ember_model::{Map, Node, Tag, Value};
use ember_vars::{Error, merge};

fn layers(files: &[(&str, &str)]) -> Vec<Node> {
    files
        .iter()
        .map(|(name, source)| ember_yaml::load(source, name).unwrap())
        .collect()
}

fn ok(files: &[(&str, &str)]) -> Map {
    merge(layers(files)).unwrap()
}

fn err(files: &[(&str, &str)]) -> Error {
    merge(layers(files)).unwrap_err()
}

fn plain(node: &Node) -> String {
    match &node.value {
        Value::Null => "~".into(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => f.to_string(),
        Value::Str(s) => s.clone(),
        Value::List(items) => format!(
            "[{}]",
            items.iter().map(plain).collect::<Vec<_>>().join(", ")
        ),
        Value::Map(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(k, v)| format!("{k}: {}", plain(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn show(map: &Map, key: &str) -> String {
    plain(map.get(key).unwrap())
}

fn no_merge_tags(node: &Node) -> bool {
    let tag_ok = matches!(node.tag, None | Some(Tag::Encrypted));
    tag_ok
        && match &node.value {
            Value::List(items) => items.iter().all(no_merge_tags),
            Value::Map(map) => map.values().all(no_merge_tags),
            _ => true,
        }
}

#[test]
fn maps_deep_merge_and_later_layers_win() {
    let vars = ok(&[
        (
            "defaults.yml",
            "app: {port: 80, tls: {enabled: false, cert: none}}\nname: base\n",
        ),
        ("all.yml", "app: {tls: {enabled: true}}\n"),
        ("web1.yml", "app: {port: 8080}\nname: web1\n"),
    ]);
    assert_eq!(
        show(&vars, "app"),
        "{port: 8080, tls: {enabled: true, cert: none}}"
    );
    assert_eq!(show(&vars, "name"), "web1");
}

#[test]
fn key_order_follows_first_definition() {
    let vars = ok(&[("a.yml", "z: 1\na: 1\n"), ("b.yml", "m: 2\nz: 2\n")]);
    assert_eq!(vars.keys().collect::<Vec<_>>(), ["z", "a", "m"]);
}

#[test]
fn lists_are_replaced_by_default() {
    let vars = ok(&[("a.yml", "pkgs: [a, b]\n"), ("b.yml", "pkgs: [c]\n")]);
    assert_eq!(show(&vars, "pkgs"), "[c]");
}

#[test]
fn rule_from_the_first_definition_applies_in_every_layer() {
    let vars = ok(&[
        ("defaults.yml", "ssh_keys: !append [ops]\n"),
        ("all.yml", "ssh_keys: [alice]\n"),
        ("web1.yml", "ssh_keys: [bob]\n"),
    ]);
    assert_eq!(show(&vars, "ssh_keys"), "[ops, alice, bob]");
}

#[test]
fn a_tag_in_a_higher_layer_applies_there_only() {
    let vars = ok(&[
        ("defaults.yml", "ssh_keys: !append [ops]\n"),
        ("all.yml", "ssh_keys: !replace [alice]\n"),
        ("web1.yml", "ssh_keys: [bob]\n"),
    ]);
    assert_eq!(show(&vars, "ssh_keys"), "[alice, bob]");

    let vars = ok(&[
        ("defaults.yml", "pkgs: [a]\n"),
        ("all.yml", "pkgs: !append [b]\n"),
        ("web1.yml", "pkgs: [c]\n"),
    ]);
    assert_eq!(show(&vars, "pkgs"), "[c]");
}

#[test]
fn prepend_and_unique() {
    let vars = ok(&[
        ("a.yml", "first: !prepend [b]\nonce: !unique [a, b]\n"),
        ("b.yml", "first: [a]\nonce: [b, c, a, c]\n"),
    ]);
    assert_eq!(show(&vars, "first"), "[a, b]");
    assert_eq!(show(&vars, "once"), "[a, b, c]");
}

#[test]
fn delete_removes_keys_at_any_depth() {
    let vars = ok(&[
        ("a.yml", "old: 1\napp: {port: 80, debug: true}\n"),
        (
            "b.yml",
            "old: !delete\napp: {debug: !delete}\nnever: !delete\n",
        ),
    ]);
    assert!(!vars.contains_key("old"));
    assert!(!vars.contains_key("never"));
    assert_eq!(show(&vars, "app"), "{port: 80}");
}

#[test]
fn delete_removes_items_from_extended_lists() {
    let vars = ok(&[
        ("a.yml", "ssh_keys: !append [ops, legacy]\n"),
        ("b.yml", "ssh_keys: [alice, !delete legacy]\n"),
    ]);
    assert_eq!(show(&vars, "ssh_keys"), "[ops, alice]");
}

#[test]
fn delete_in_a_replaced_list_is_an_error() {
    let error = err(&[("a.yml", "pkgs: [a]\n"), ("b.yml", "pkgs: [!delete a]\n")]);
    assert_eq!(
        error.message,
        "`!delete` inside a list needs a rule on the list"
    );
    assert_eq!(error.origin.to_string(), "b.yml:1:8");
}

#[test]
fn merge_by_merges_entries_with_the_same_key() {
    let vars = ok(&[
        (
            "defaults.yml",
            "users: !merge_by:name\n  - {name: alice, groups: !append [sudo], shell: /bin/bash}\n  - {name: bob, groups: [dev]}\n",
        ),
        (
            "web1.yml",
            "users:\n  - {name: bob, groups: [deploy]}\n  - {name: alice, groups: [web]}\n  - {name: carol}\n",
        ),
    ]);
    assert_eq!(
        show(&vars, "users"),
        "[{name: alice, groups: [sudo, web], shell: /bin/bash}, {name: bob, groups: [deploy]}, {name: carol}]"
    );
}

#[test]
fn merge_by_deletes_entries() {
    let vars = ok(&[
        (
            "a.yml",
            "users: !merge_by:name [{name: alice}, {name: bob}]\n",
        ),
        (
            "b.yml",
            "users: [!delete {name: alice}, !delete {name: nobody}]\n",
        ),
    ]);
    assert_eq!(show(&vars, "users"), "[{name: bob}]");
}

#[test]
fn merge_by_entry_can_be_replaced_whole() {
    let vars = ok(&[
        (
            "a.yml",
            "users: !merge_by:name [{name: bob, shell: zsh, groups: [a]}]\n",
        ),
        ("b.yml", "users: [!replace {name: bob, groups: [b]}]\n"),
    ]);
    assert_eq!(show(&vars, "users"), "[{name: bob, groups: [b]}]");
}

#[test]
fn merge_by_needs_the_key_in_every_entry() {
    let error = err(&[
        ("a.yml", "users: !merge_by:name [{name: alice}]\n"),
        ("b.yml", "users: [{nmae: bob}]\n"),
    ]);
    assert_eq!(error.message, "this entry has no `name`");
    assert_eq!(error.origin.to_string(), "b.yml:1:9");
}

#[test]
fn merge_by_rejects_two_entries_with_the_same_key_in_one_list() {
    let error = err(&[("a.yml", "users: !merge_by:name [{name: a}, {name: a}]\n")]);
    assert_eq!(error.message, "this list has two entries with name `a`");
}

#[test]
fn extending_something_that_is_not_a_list_is_an_error() {
    let error = err(&[
        ("a.yml", "pkgs: nginx\n"),
        ("b.yml", "pkgs: !append [git]\n"),
    ]);
    assert_eq!(error.message, "`!append` needs a list to extend");
    assert_eq!(
        error.hint.as_deref(),
        Some("the value below it, from a.yml:1:7, is a single value")
    );
}

#[test]
fn extending_an_empty_value_starts_a_list() {
    let vars = ok(&[("a.yml", "pkgs:\n"), ("b.yml", "pkgs: !append [git]\n")]);
    assert_eq!(show(&vars, "pkgs"), "[git]");
}

#[test]
fn replace_stops_deep_merging() {
    let vars = ok(&[
        ("a.yml", "app: {port: 80, tls: true}\n"),
        ("b.yml", "app: !replace {port: 81}\n"),
    ]);
    assert_eq!(show(&vars, "app"), "{port: 81}");

    let vars = ok(&[
        ("a.yml", "limits: !replace {cpu: 1, mem: 2}\n"),
        ("b.yml", "limits: {cpu: 4}\n"),
        ("c.yml", "limits: {mem: 8}\n"),
    ]);
    assert_eq!(show(&vars, "limits"), "{mem: 8}");
}

#[test]
fn rules_apply_to_nested_variables() {
    let vars = ok(&[
        ("a.yml", "nginx: {modules: !append [ssl]}\n"),
        ("b.yml", "nginx: {modules: [gzip]}\n"),
    ]);
    assert_eq!(show(&vars, "nginx"), "{modules: [ssl, gzip]}");
}

#[test]
fn merged_values_remember_their_origin() {
    let vars = ok(&[
        (
            "defaults.yml",
            "app: {port: 80, user: www}\nkeys: !append [ops]\n",
        ),
        ("web1.yml", "app: {port: 8080}\nkeys: [alice]\n"),
    ]);
    let Value::Map(app) = &vars.get("app").unwrap().value else {
        panic!()
    };
    assert_eq!(app.get("port").unwrap().origin.to_string(), "web1.yml:1:13");
    assert_eq!(
        app.get("user").unwrap().origin.to_string(),
        "defaults.yml:1:23"
    );
    let Value::List(keys) = &vars.get("keys").unwrap().value else {
        panic!()
    };
    assert_eq!(&*keys[0].origin.file, "defaults.yml");
    assert_eq!(&*keys[1].origin.file, "web1.yml");
}

#[test]
fn only_encrypted_tags_survive() {
    let vars = ok(&[
        (
            "a.yml",
            "db: {password: !encrypted age1abc, hosts: !append [a]}\n",
        ),
        ("b.yml", "db: {hosts: [!delete a, b]}\nold: !delete\n"),
    ]);
    let db = vars.get("db").unwrap();
    assert!(no_merge_tags(db));
    let Value::Map(db) = &db.value else { panic!() };
    assert_eq!(db.get("password").unwrap().tag, Some(Tag::Encrypted));
}

#[test]
fn empty_layers_are_skipped() {
    let vars = ok(&[("a.yml", "x: 1\n"), ("empty.yml", ""), ("b.yml", "y: 2\n")]);
    assert_eq!(vars.len(), 2);
}

#[test]
fn a_layer_must_be_a_map() {
    assert_eq!(
        err(&[("a.yml", "- x\n")]).message,
        "variables must be a map of names to values"
    );
}
