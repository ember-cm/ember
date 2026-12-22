use std::path::Path;
use std::sync::Arc;

use ember_inventory::{ALL, Inventory};
use ember_model::{Map, Node, Origin, Value};

pub const NAMES: [&str; 8] = [
    "check_mode",
    "facts",
    "hostvars",
    "inventory_hostname",
    "inventory_hostname_short",
    "group_names",
    "groups",
    "playbook_dir",
];

pub fn for_host(inventory: &Inventory, host: &str, playbook: Option<&Path>) -> Map {
    let origin = Origin {
        file: Arc::from("built-in"),
        line: 0,
        column: 0,
    };
    let node = |value: Value| Node {
        value,
        tag: None,
        origin: origin.clone(),
    };
    let text = |value: &str| node(Value::Str(value.to_owned()));
    let list = |items: Vec<&str>| node(Value::List(items.into_iter().map(text).collect()));
    let mut out = Map::new();
    out.insert("inventory_hostname".to_owned(), text(host));
    let short = host.split('.').next().unwrap_or(host);
    out.insert("inventory_hostname_short".to_owned(), text(short));
    let mut names: Vec<&str> = inventory
        .groups_of(host)
        .into_iter()
        .filter(|group| *group != ALL)
        .collect();
    names.sort_unstable();
    out.insert("group_names".to_owned(), list(names));
    let mut groups = Map::new();
    groups.insert(ALL.to_owned(), list(inventory.matching(&[ALL.to_owned()])));
    for group in inventory.groups().filter(|group| *group != ALL) {
        groups.insert(
            group.to_owned(),
            list(inventory.matching(&[group.to_owned()])),
        );
    }
    out.insert("groups".to_owned(), node(Value::Map(groups)));
    if let Some(dir) = playbook
        .and_then(Path::parent)
        .map(|dir| {
            if dir.as_os_str().is_empty() {
                Path::new(".")
            } else {
                dir
            }
        })
        .and_then(|dir| std::path::absolute(dir).ok())
    {
        out.insert("playbook_dir".to_owned(), text(&dir.to_string_lossy()));
    }
    out
}
