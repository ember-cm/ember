#![cfg(test)]

use ember_model::{Node, Tag, Value};
use ember_yaml::{Error, MAX_ALIAS_NODES, load};

fn ok(source: &str) -> Node {
    load(source, "vars.yml").unwrap()
}

fn err(source: &str) -> Error {
    load(source, "vars.yml").unwrap_err()
}

fn get<'a>(node: &'a Node, key: &str) -> &'a Node {
    match &node.value {
        Value::Map(map) => map.get(key).unwrap(),
        other => panic!("not a map: {other:?}"),
    }
}

fn items(node: &Node) -> &[Node] {
    match &node.value {
        Value::List(items) => items,
        other => panic!("not a list: {other:?}"),
    }
}

fn keys(node: &Node) -> Vec<&str> {
    match &node.value {
        Value::Map(map) => map.keys().map(String::as_str).collect(),
        other => panic!("not a map: {other:?}"),
    }
}

#[test]
fn empty_file_is_null() {
    let node = ok("");
    assert_eq!(node.value, Value::Null);
    assert_eq!(node.origin.to_string(), "vars.yml:1:1");
}

#[test]
fn plain_scalars_follow_yaml_1_2_core() {
    let doc = ok(
        "a: ~\nb: null\nc: true\nd: False\ne: 42\nf: -7\ng: 0o644\nh: 0x1F\ni: 1.5\nj: .5\nk: 1e3\nl: .inf\nm: -.Inf\nn: text\no: 0\n",
    );
    assert_eq!(get(&doc, "a").value, Value::Null);
    assert_eq!(get(&doc, "b").value, Value::Null);
    assert_eq!(get(&doc, "c").value, Value::Bool(true));
    assert_eq!(get(&doc, "d").value, Value::Bool(false));
    assert_eq!(get(&doc, "e").value, Value::Int(42));
    assert_eq!(get(&doc, "f").value, Value::Int(-7));
    assert_eq!(get(&doc, "g").value, Value::Int(0o644));
    assert_eq!(get(&doc, "h").value, Value::Int(31));
    assert_eq!(get(&doc, "i").value, Value::Float(1.5));
    assert_eq!(get(&doc, "j").value, Value::Float(0.5));
    assert_eq!(get(&doc, "k").value, Value::Float(1000.0));
    assert_eq!(get(&doc, "l").value, Value::Float(f64::INFINITY));
    assert_eq!(get(&doc, "m").value, Value::Float(f64::NEG_INFINITY));
    assert_eq!(get(&doc, "n").value, Value::Str("text".into()));
    assert_eq!(get(&doc, "o").value, Value::Int(0));
}

#[test]
fn nan_is_a_float() {
    assert!(matches!(get(&ok("a: .nan"), "a").value, Value::Float(f) if f.is_nan()));
}

#[test]
fn quoted_scalars_are_always_text() {
    let doc = ok("a: 'yes'\nb: \"0644\"\nc: 'true'\nd: \"42\"\n");
    assert_eq!(get(&doc, "a").value, Value::Str("yes".into()));
    assert_eq!(get(&doc, "b").value, Value::Str("0644".into()));
    assert_eq!(get(&doc, "c").value, Value::Str("true".into()));
    assert_eq!(get(&doc, "d").value, Value::Str("42".into()));
}

#[test]
fn leading_zero_is_rejected_with_an_octal_hint() {
    let error = err("x: 1\nmode: 0644\n");
    assert_eq!(error.origin.to_string(), "vars.yml:2:7");
    assert!(error.message.contains("leading zero"));
    assert_eq!(
        error.hint.as_deref(),
        Some("quote it ('0644') if it is text, or write 0o644 for an octal number")
    );
}

#[test]
fn leading_zero_without_octal_digits_only_suggests_quoting() {
    assert_eq!(
        err("zip: 08150").hint.as_deref(),
        Some("quote it ('08150') if it is text")
    );
}

#[test]
fn yaml_1_1_booleans_are_rejected() {
    for word in ["yes", "No", "ON", "off"] {
        let error = err(&format!("enabled: {word}"));
        assert!(error.message.contains("ambiguous"), "{word}");
    }
    let error = err("country: NO");
    assert_eq!(
        error.hint.as_deref(),
        Some("write true or false, or quote it ('NO') if it is text")
    );
}

#[test]
fn yaml_1_1_boolean_keys_are_rejected() {
    assert!(err("on: push").message.contains("ambiguous"));
    assert_eq!(
        get(&ok("'on': push"), "on").value,
        Value::Str("push".into())
    );
}

#[test]
fn other_words_stay_text() {
    let doc = ok("a: y\nb: n\nc: yEs\n");
    assert_eq!(get(&doc, "a").value, Value::Str("y".into()));
    assert_eq!(get(&doc, "c").value, Value::Str("yEs".into()));
}

#[test]
fn huge_integer_is_an_error() {
    assert!(err("a: 99999999999999999999").message.contains("64-bit"));
}

#[test]
fn tags_and_positions_are_kept() {
    let doc = ok(
        "ssh_keys: !append []\nusers: !merge_by:name\n  - {name: alice}\n  - !delete {name: bob}\nold: !delete\nall: !replace [a]\n",
    );
    let keys_node = get(&doc, "ssh_keys");
    assert_eq!(keys_node.tag, Some(Tag::Append));
    assert_eq!(keys_node.origin.to_string(), "vars.yml:1:11");
    let users = get(&doc, "users");
    assert_eq!(users.tag, Some(Tag::MergeBy("name".into())));
    let entries = items(users);
    assert_eq!(entries[0].tag, None);
    assert_eq!(entries[1].tag, Some(Tag::Delete));
    assert_eq!(entries[1].origin.to_string(), "vars.yml:4:5");
    assert_eq!(get(&doc, "old").tag, Some(Tag::Delete));
    assert_eq!(get(&doc, "old").value, Value::Null);
    assert_eq!(get(&doc, "all").tag, Some(Tag::Replace));
}

#[test]
fn encrypted_keeps_the_text_verbatim() {
    let doc = ok("a: !encrypted 0644\nb: !encrypted yes\n");
    assert_eq!(get(&doc, "a").value, Value::Str("0644".into()));
    assert_eq!(get(&doc, "a").tag, Some(Tag::Encrypted));
    assert_eq!(get(&doc, "b").value, Value::Str("yes".into()));
}

#[test]
fn list_tags_on_other_kinds_are_rejected() {
    let error = err("a: !append text");
    assert_eq!(error.message, "`!append` cannot be used on a single value");
    assert_eq!(error.hint.as_deref(), Some("it applies to lists only"));
    assert_eq!(
        err("a: !merge_by:name {x: 1}").message,
        "`!merge_by:name` cannot be used on a map"
    );
    assert_eq!(
        err("a: !encrypted [x]").message,
        "`!encrypted` cannot be used on a list"
    );
}

#[test]
fn unknown_and_foreign_tags_are_rejected() {
    assert_eq!(err("a: !apend []").message, "unknown tag `!apend`");
    assert!(err("a: !!str 5").message.starts_with("unsupported tag"));
    assert_eq!(
        err("a: !vault |\n  $ANSIBLE_VAULT;1.1;AES256\n")
            .hint
            .as_deref(),
        Some("encrypt single values with !encrypted")
    );
    assert_eq!(err("a: !merge_by []").message, "`!merge_by` needs a key");
    assert_eq!(err("a: !merge_by: []").message, "invalid tag `!merge_by:`");
}

#[test]
fn duplicate_keys_point_at_the_first_definition() {
    let error = err("a: 1\nb: 2\na: 3\n");
    assert_eq!(error.message, "duplicate key `a`");
    assert_eq!(error.origin.to_string(), "vars.yml:3:1");
    assert_eq!(
        error.hint.as_deref(),
        Some("it is first defined at vars.yml:1:1")
    );
}

#[test]
fn quoted_and_plain_keys_are_the_same_key() {
    assert_eq!(err("a: 1\n'a': 2\n").message, "duplicate key `a`");
}

#[test]
fn keys_must_be_plain_text() {
    assert!(err("[a]: 1").message.contains("keys must be text"));
    assert_eq!(err("!append a: 1").message, "keys cannot have tags");
    assert_eq!(
        err("a: &k x\n*k : 1\n").message,
        "aliases cannot be used as keys"
    );
}

#[test]
fn anchors_and_aliases_copy_values() {
    let doc = ok("base: &b {port: 80, hosts: [a, b]}\ncopy: *b\n");
    assert_eq!(get(&doc, "base"), get(&doc, "copy"));
}

#[test]
fn merge_keys_fill_in_missing_entries() {
    let doc = ok("base: &b {a: 1, b: 2}\nchild:\n  <<: *b\n  b: 20\n  c: 3\n");
    let child = get(&doc, "child");
    assert_eq!(keys(child), ["b", "c", "a"]);
    assert_eq!(get(child, "a").value, Value::Int(1));
    assert_eq!(get(child, "b").value, Value::Int(20));
}

#[test]
fn merge_key_lists_prefer_earlier_maps() {
    let doc = ok("x: &x {a: 1}\ny: &y {a: 2, b: 2}\nz:\n  <<: [*x, *y]\n");
    let z = get(&doc, "z");
    assert_eq!(get(z, "a").value, Value::Int(1));
    assert_eq!(get(z, "b").value, Value::Int(2));
}

#[test]
fn quoted_merge_key_is_a_normal_key() {
    let doc = ok("'<<': 1");
    assert_eq!(get(&doc, "<<").value, Value::Int(1));
}

#[test]
fn merge_key_needs_maps() {
    assert_eq!(
        err("a:\n  <<: 5\n").message,
        "`<<` takes a map or a list of maps"
    );
    assert_eq!(
        err("a:\n  <<: [{b: 1}, 5]\n").message,
        "`<<` takes a map or a list of maps"
    );
}

#[test]
fn alias_expansion_is_limited() {
    let mut source = String::from("a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n");
    for level in 1..8 {
        let previous = level - 1;
        let refs = vec![format!("*a{previous}"); 10].join(", ");
        source.push_str(&format!("a{level}: &a{level} [{refs}]\n"));
    }
    let error = err(&source);
    assert_eq!(
        error.message,
        format!("aliases expand to more than {MAX_ALIAS_NODES} values")
    );
}

#[test]
fn deep_nesting_is_rejected() {
    let source = format!("{}{}", "[".repeat(200), "]".repeat(200));
    assert!(err(&source).message.contains("nested deeper"));
    let source = format!("{}{}", "[".repeat(500), "]".repeat(500));
    assert!(load(&source, "vars.yml").is_err());
}

#[test]
fn aliases_cannot_build_deep_nesting() {
    let mut source = String::from("a0: &a0 [x]\n");
    for level in 1..200 {
        let previous = level - 1;
        source.push_str(&format!("a{level}: &a{level} [[[[*a{previous}]]]]\n"));
    }
    assert!(err(&source).message.contains("nested deeper"));
}

#[test]
fn unknown_alias_is_an_error() {
    assert!(load("a: *nope", "vars.yml").is_err());
}

#[test]
fn several_documents_are_rejected() {
    let error = err("a: 1\n---\nb: 2\n");
    assert_eq!(error.message, "a file must contain one YAML document");
}

#[test]
fn syntax_errors_carry_a_position() {
    let error = err("a: [1, 2\nb: 3\n");
    assert_eq!(&*error.origin.file, "vars.yml");
    assert!(error.origin.line >= 1);
}

#[test]
fn error_display_has_position_message_and_hint() {
    assert_eq!(
        err("mode: 0755").to_string(),
        "vars.yml:1:7: `0755` has a leading zero, which Ansible and YAML 1.2 read differently\n  hint: quote it ('0755') if it is text, or write 0o755 for an octal number"
    );
}

#[test]
fn map_order_is_file_order() {
    assert_eq!(keys(&ok("z: 1\na: 2\nm: 3\n")), ["z", "a", "m"]);
}
