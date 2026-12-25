#![cfg(test)]

use ember_model::{Map, Node, Tag, Value};
use ember_template::Templar;

fn vars(source: &str) -> Map {
    match ember_yaml::load(source, "vars.yml").unwrap().value {
        Value::Map(map) => map,
        Value::Null => Map::new(),
        other => panic!("not a map: {other:?}"),
    }
}

fn node(source: &str) -> Node {
    ember_yaml::load(source, "task.yml").unwrap()
}

fn render(vars_source: &str, value: &str) -> Node {
    let vars = vars(vars_source);
    let templar = Templar::new(&vars).running();
    templar.render(&node(value)).unwrap().unwrap()
}

fn text(vars_source: &str, value: &str) -> String {
    match render(vars_source, value).value {
        Value::Str(text) => text,
        other => panic!("not text: {other:?}"),
    }
}

fn error(vars_source: &str, value: &str) -> String {
    let vars = vars(vars_source);
    let templar = Templar::new(&vars).running();
    templar.render(&node(value)).unwrap_err().to_string()
}

#[test]
fn a_single_expression_keeps_its_type() {
    let out = render("ports: [80, 443]\n", "'{{ ports }}'");
    let Value::List(items) = out.value else {
        panic!("not a list")
    };
    assert_eq!(items.len(), 2);
    assert_eq!(render("n: 3\n", "'{{ n + 1 }}'").value, Value::Int(4));
    assert_eq!(render("", "'{{ true }}'").value, Value::Bool(true));
}

#[test]
fn mixed_text_renders_to_a_string() {
    assert_eq!(text("n: 3\n", "'port {{ n }}'"), "port 3");
    assert_eq!(text("n: 3\n", "'{{ n }}{{ n }}'"), "33");
}

#[test]
fn variables_resolve_through_other_variables() {
    let source = "base: /srv\napp: '{{ base }}/app'\nlogs: '{{ app }}/logs'\n";
    assert_eq!(text(source, "'{{ logs }}'"), "/srv/app/logs");
}

#[test]
fn only_referenced_variables_are_rendered() {
    let source = "broken: '{{ nope }}'\nfine: ok\n";
    assert_eq!(text(source, "'{{ fine }}'"), "ok");
}

#[test]
fn a_variable_that_refers_to_itself_is_an_error() {
    let message = error("a: '{{ b }}'\nb: '{{ a }}'\n", "'{{ a }}'");
    assert!(message.contains("refers to itself"), "{message}");
    assert!(message.contains("a -> b -> a"), "{message}");
}

#[test]
fn undefined_names_are_errors_with_the_name() {
    let message = error("", "'{{ missing }}'");
    assert!(message.contains("undefined"), "{message}");
    assert!(message.contains("`missing`"), "{message}");
    let message = error("a: {}\n", "'{{ a.b }}'");
    assert!(message.contains("undefined"), "{message}");
}

#[test]
fn default_covers_undefined_values() {
    assert_eq!(text("", "'{{ missing | default(\"x\") }}'"), "x");
    assert_eq!(text("a: {}\n", "'{{ a.b | default(\"y\") }}'"), "y");
    assert_eq!(text("e: ''\n", "'{{ e | default(\"z\", true) }}'"), "z");
}

#[test]
fn omit_removes_the_key() {
    let out = render("", "{a: 1, b: '{{ omit }}', c: [1, '{{ omit }}']}");
    let Value::Map(map) = out.value else {
        panic!("not a map")
    };
    assert!(!map.contains_key("b"));
    let Some(Value::List(items)) = map.get("c").map(|node| &node.value) else {
        panic!("no list")
    };
    assert_eq!(items.len(), 1);
    let out = render("", "{a: \"{{ x | default(omit) }}\"}");
    let Value::Map(map) = out.value else {
        panic!("not a map")
    };
    assert!(map.is_empty());
}

#[test]
fn slices_read_the_variable_they_slice() {
    let source = "numbers: [1, 2, 3, 4]\nkeep: 1\ntokens: [!encrypted a, !encrypted b]\n";
    assert_eq!(
        text(source, "'{{ numbers[keep:] | join(\",\") }}'"),
        "2,3,4"
    );
    assert_eq!(text(source, "'{{ numbers[:2] | join(\",\") }}'"), "1,2");
    assert_eq!(
        text(
            source,
            "'{{ (numbers | reverse | list)[keep:] | join(\",\") }}'"
        ),
        "3,2,1"
    );
    assert_eq!(render(source, "'{{ tokens[1:] }}'").tag, Some(Tag::Secret));
    assert_eq!(render(source, "'{{ numbers[keep:] }}'").tag, None);
}

#[test]
fn secrets_spread_to_what_uses_them() {
    let source = "password: !encrypted hunter2\nurl: 'mysql://root:{{ password }}@db'\nname: db\n";
    assert_eq!(render(source, "'{{ url }}'").tag, Some(Tag::Secret));
    assert_eq!(
        render(source, "'{{ password | length }}'").tag,
        Some(Tag::Secret)
    );
    assert_eq!(render(source, "'{{ name }}'").tag, None);
    let source = "users: {alice: {password: !encrypted x}}\n";
    assert_eq!(render(source, "'{{ users }}'").tag, Some(Tag::Secret));
}

#[test]
fn conditions_are_bare_expressions() {
    let vars = vars("env: prod\nlist: [1]\n");
    let templar = Templar::new(&vars);
    assert!(templar.condition(&node("env == 'prod'")).unwrap().0);
    assert!(
        !templar
            .condition(&node("[env == 'prod', list | length > 1]"))
            .unwrap()
            .0
    );
    assert!(templar.condition(&node("true")).unwrap().0);
    let message = templar
        .condition(&node("'{{ env }}'"))
        .unwrap_err()
        .to_string();
    assert!(message.contains("without {{ }}"), "{message}");
}

#[test]
fn templates_keep_the_trailing_newline_and_trim_blocks() {
    let vars = vars("items: [a, b]\n");
    let templar = Templar::new(&vars);
    let origin = node("x").origin;
    let (out, _) = templar
        .template("{% for i in items %}\n{{ i }}\n{% endfor %}\n", &origin)
        .unwrap();
    assert_eq!(out, "a\nb\n");
}

#[test]
fn template_errors_point_at_the_line() {
    let vars = vars("");
    let templar = Templar::new(&vars);
    let origin = node("x").origin;
    let message = templar
        .template("one\ntwo\n{{ missing }}\n", &origin)
        .unwrap_err()
        .to_string();
    assert!(message.starts_with("task.yml:3:"), "{message}");
}

#[test]
fn bool_reads_words() {
    for (input, expected) in [
        ("yes", true),
        ("On", true),
        ("1", true),
        ("no", false),
        ("", false),
    ] {
        let vars = vars(&format!("v: '{input}'\n"));
        let templar = Templar::new(&vars);
        let out = templar.render(&node("'{{ v | bool }}'")).unwrap().unwrap();
        assert_eq!(out.value, Value::Bool(expected), "{input}");
    }
}

#[test]
fn comment_styles() {
    assert_eq!(
        text("m: \"a\\nb\"\n", "'{{ m | comment }}'"),
        "#\n# a\n# b\n#"
    );
    assert_eq!(
        text("", "'{{ \"managed\" | comment(\"xml\") }}'"),
        "<!--\n -\n - managed\n -\n-->"
    );
    assert_eq!(text("", "'{{ \"x\" | comment(\"c\") }}'"), "//\n// x\n//");
    assert_eq!(
        text("", "'{{ \"x\" | comment(\"cblock\") }}'"),
        "/*\n *\n * x\n *\n */"
    );
}

#[test]
fn json_matches_python_defaults() {
    let source = "v: {b: 1, a: [true, null, 'é'], f: 1.5}\n";
    assert_eq!(
        text(source, "'{{ v | to_json }}'"),
        r#"{"b": 1, "a": [true, null, "\u00e9"], "f": 1.5}"#
    );
    assert_eq!(
        text(source, "'{{ v | to_nice_json }}'"),
        "{\n    \"a\": [\n        true,\n        null,\n        \"\\u00e9\"\n    ],\n    \"b\": 1,\n    \"f\": 1.5\n}"
    );
    assert_eq!(
        render("j: '{\"k\": [1]}'\n", "'{{ (j | from_json).k[0] }}'").value,
        Value::Int(1)
    );
}

#[test]
fn base64_and_items() {
    assert_eq!(text("", "'{{ \"aGk=\" | b64decode }}'"), "hi");
    assert_eq!(text("", "'{{ \"hi\" | b64encode }}'"), "aGk=");
    assert_eq!(
        text(
            "m: {a: 1, b: 2}\n",
            "'{{ m | dict2items | map(attribute=\"key\") | join(\",\") }}'"
        ),
        "a,b"
    );
    assert_eq!(
        render("l: [{key: a, value: 1}]\n", "'{{ (l | items2dict).a }}'").value,
        Value::Int(1)
    );
}

fn raw(vars_source: &str, jinja: &str) -> Value {
    let vars = vars(vars_source);
    let templar = Templar::new(&vars);
    let mut input = node("x");
    input.value = Value::Str(jinja.to_owned());
    templar.render(&input).unwrap().unwrap().value
}

#[test]
fn regex_filters_and_tests() {
    let text = |jinja: &str| raw("", jinja);
    assert_eq!(
        text(r#"{{ "ab12" | regex_replace("([a-z]+)(\d+)", "\2-\1") }}"#),
        Value::Str("12-ab".to_owned())
    );
    assert_eq!(
        text(r#"{{ "user=bob" | regex_replace("=(?P<v>\w+)", ":\g<v>") }}"#),
        Value::Str("user:bob".to_owned())
    );
    assert_eq!(
        text(r#"{{ "a$b" | regex_replace("b", "$1") }}"#),
        Value::Str("a$$1".to_owned())
    );
    assert_eq!(
        text(r#"{{ "key=val" | regex_search("=(\w+)", "\1") | first }}"#),
        Value::Str("val".to_owned())
    );
    assert_eq!(text(r#"{{ "hello" is search("ll") }}"#), Value::Bool(true));
    assert_eq!(text(r#"{{ "hello" is match("ll") }}"#), Value::Bool(false));
}

#[test]
fn result_tests() {
    let source = "r: {changed: true, failed: false}\ns: {skipped: true}\n";
    assert_eq!(
        render(source, "'{{ r is changed }}'").value,
        Value::Bool(true)
    );
    assert_eq!(
        render(source, "'{{ r is succeeded }}'").value,
        Value::Bool(true)
    );
    assert_eq!(
        render(source, "'{{ s is skipped }}'").value,
        Value::Bool(true)
    );
    assert_eq!(
        render(source, "'{{ s is changed }}'").value,
        Value::Bool(false)
    );
}

#[test]
fn subelements_and_flatten() {
    let source = "users:\n  a: {keys: [k1, k2]}\n  b: {}\n";
    assert_eq!(
        text(
            source,
            "'{{ users | subelements(\"keys\", skip_missing=true) | map(\"last\") | join(\",\") }}'"
        ),
        "k1,k2"
    );
    assert!(error(source, "'{{ users | subelements(\"keys\") }}'").contains("keys"));
    assert_eq!(
        text(
            "l: [1, [2, [3, null]]]\n",
            "'{{ l | flatten | join(\",\") }}'"
        ),
        "1,2,3"
    );
    assert_eq!(
        render("l: [1, [2, [3]]]\n", "'{{ l | flatten(1) | length }}'").value,
        Value::Int(3)
    );
}

#[test]
fn paths() {
    assert_eq!(
        text("", "'{{ \"/etc/nginx/nginx.conf\" | basename }}'"),
        "nginx.conf"
    );
    assert_eq!(
        text("", "'{{ \"/etc/nginx/nginx.conf\" | dirname }}'"),
        "/etc/nginx"
    );
    assert_eq!(text("", "'{{ \"/etc\" | dirname }}'"), "/");
}

#[test]
fn seeded_random_and_password_hash() {
    let source = "inventory_hostname: web1.example.com\n";
    assert_eq!(
        render(source, "'{{ 65534 | random(seed=inventory_hostname) }}'").value,
        Value::Int(32220)
    );
    assert_eq!(
        text(
            "",
            "'{{ \"secret\" | password_hash(\"sha512\", \"1234\") }}'"
        ),
        "$6$1234$BOQxvdWQLiwqeprXopN3zwgtru88iFri8OqnE4rZ5mFJvVNoLRye.w8ZXS/seM0vL4vsZ9IlyVxasvGWD77DS."
    );
    let hashed = text("", "'{{ \"secret\" | password_hash(\"sha512\") }}'");
    assert!(
        hashed.starts_with("$6$") && hashed.len() == 3 + 16 + 1 + 86,
        "{hashed}"
    );
}

#[test]
fn ternary_combine_mandatory() {
    assert_eq!(
        text("f: true\n", "'{{ f | ternary(\"on\", \"off\") }}'"),
        "on"
    );
    let out = text(
        "a: {x: {y: 1}, l: [1]}\nb: {x: {z: 2}, l: [2]}\n",
        "'{{ a | combine(b, recursive=true, list_merge=\"append\") | to_json }}'",
    );
    assert_eq!(out, r#"{"x": {"y": 1, "z": 2}, "l": [1, 2]}"#);
    assert!(error("", "'{{ nope | mandatory }}'").contains("undefined"));
}

#[test]
fn encrypted_values_are_unknown_and_decrypted_ones_are_secret_text() {
    let mut vars = vars("k: !encrypted sealed\n");
    let templar = Templar::new(&vars).running();
    templar.render(&node("'{{ k }}'")).unwrap();
    assert!(templar.used_shapes());
    if let Some(k) = vars.get_mut("k") {
        k.value = Value::Str("age1{{ x }}".to_owned());
        k.tag = Some(Tag::Decrypted);
    }
    let templar = Templar::new(&vars).running();
    let out = templar.render(&node("'{{ k }}'")).unwrap().unwrap();
    assert!(!templar.used_shapes());
    assert_eq!(out.tag, Some(Tag::Secret));
    assert_eq!(out.value, Value::Str("age1{{ x }}".to_owned()));
}

#[test]
fn password_hashes_wait_for_the_run() {
    let vars = vars("k: plain\n");
    let templar = Templar::new(&vars);
    let hashed = "'{{ k | password_hash(\"sha512\", \"salt\", rounds=999999999) }}'";
    templar.render(&node(hashed)).unwrap();
    assert!(templar.used_shapes());
    let wrong = "'{{ k | password_hash(\"sha512\", \"salt\", round=5000) }}'";
    assert!(templar.render(&node(wrong)).is_err());
}

#[test]
fn python_methods_work_and_mutation_explains_the_alternative() {
    assert_eq!(text("s: a-b\n", "'{{ s.split(\"-\") | last }}'"), "b");
    assert_eq!(
        text(
            "m: {a: 1}\n",
            "'{% for k, v in m.items() %}{{ k }}{{ v }}{% endfor %}'"
        ),
        "a1"
    );
    let message = error("l: []\n", "'{% set _ = l.append(1) %}'");
    assert!(message.contains("namespace"), "{message}");
}

#[test]
fn backslashes_in_expression_strings_are_literal() {
    assert_eq!(
        raw(
            "f: a.tar.gz\n",
            r"{{ f | regex_replace('\.tar\.gz$', '') }}"
        ),
        Value::Str("a".to_owned())
    );
    assert_eq!(
        raw("", r"x\y {{ 'a\b' }}"),
        Value::Str(r"x\y a\b".to_owned())
    );
}

#[test]
fn int_needs_a_number_or_a_default() {
    assert_eq!(render("", "'{{ \" 12 \" | int }}'").value, Value::Int(12));
    assert_eq!(render("", "'{{ \"x\" | int(5) }}'").value, Value::Int(5));
    assert!(error("", "'{{ \"x\" | int }}'").contains("cannot convert"));
}

#[test]
fn urlencode_like_query_strings() {
    assert_eq!(text("", "'{{ \"/a b/\" | urlencode }}'"), "/a%20b/");
    assert_eq!(text("", "'{{ {\"b\": \"x y\"} | urlencode }}'"), "b=x+y");
}

#[test]
fn env_reads_the_environment_and_is_always_secret() {
    let out = render("", "'{{ env(\"CARGO_MANIFEST_DIR\") }}'");
    assert_eq!(out.tag, Some(Tag::Secret));
    assert_eq!(out.value, Value::Str(env!("CARGO_MANIFEST_DIR").to_owned()));
    let out = render("d: '{{ env(\"CARGO_MANIFEST_DIR\") }}/x'\n", "'{{ d }}'");
    assert_eq!(out.tag, Some(Tag::Secret));
    assert_eq!(
        text(
            "",
            "'{{ env(\"EMBER_SURELY_UNSET_VARIABLE\", \"fallback\") }}'"
        ),
        "fallback"
    );
    assert_eq!(
        text(
            "",
            "'{{ env(\"EMBER_SURELY_UNSET_VARIABLE\", default=\"kw\") }}'"
        ),
        "kw"
    );
    let message = error("", "'{{ env(\"EMBER_SURELY_UNSET_VARIABLE\") }}'");
    assert!(message.contains("is not set"), "{message}");
    assert_eq!(render("", "'{{ 1 }}'").tag, None);
}

#[test]
fn managed_notice_and_hints_for_other_names() {
    assert_eq!(
        text("", "'{{ managed | comment }}'"),
        "#\n# Managed by Ember: local changes will be overwritten\n#"
    );
    assert_eq!(text("managed: Mine\n", "'{{ managed }}'"), "Mine");
    let message = error("", "'{{ ansible_managed }}'");
    assert!(message.contains("use `managed`"), "{message}");
    let message = error("", "'{{ lookup(\"env\", \"HOME\") }}'");
    assert!(message.contains("env('NAME')"), "{message}");
    let message = error("", "'{{ \"%02d\" % 7 }}'");
    assert!(message.contains("format(value)"), "{message}");
    assert_eq!(text("", "'{{ \"%02d\" | format(7) }}'"), "07");
    let message = error("", "'{{ ansible_distribution_release }}'");
    assert!(message.contains("use `facts.os.codename`"), "{message}");
    let message = error("", "'{{ hostvars }} {{ ansible_managed }}'");
    assert!(message.contains("not defined: `hostvars`"), "{message}");
}

fn string(text: &str) -> Node {
    let mut out = node("x");
    out.value = Value::Str(text.to_owned());
    out
}

fn registered() -> ember_model::Shape {
    use ember_model::Shape;
    Shape::map([
        ("rc", Shape::Unknown),
        ("stdout", Shape::Unknown),
        ("stdout_lines", Shape::List(Box::new(Shape::Unknown))),
        ("changed", Shape::Unknown),
    ])
}

#[test]
fn shapes_catch_misspelled_fields_before_the_run() {
    let vars = vars("x: 1");
    let templar = Templar::new(&vars);
    templar.bind_shape("result", registered());
    let ok = [
        "{{ result.stdout }}",
        "{{ result.stdout | from_json }}",
        "{{ result.stdout_lines[3].split()[1] | int + 1 }}",
        "{% for line in result.stdout_lines %}{{ line.anything }}{% endfor %}",
        "{{ (result.rc == 0) | ternary('a', 'b') }}",
        "{{ result is changed }}",
        "{{ result.stdout if result.rc else x }}",
    ];
    for template in ok {
        templar.forget_shapes();
        let rendered = templar.render(&string(template));
        assert!(rendered.is_ok(), "{template}: {:?}", rendered.err());
        assert!(templar.used_shapes(), "{template}");
    }
    let message = templar
        .render(&node("'{{ result.stdotu }}'"))
        .unwrap_err()
        .to_string();
    assert!(
        message.contains("`result` has no `stdotu`; it has rc, stdout"),
        "{message}"
    );
    let message = templar
        .render(&node("'{{ result.stdout ~ missing }}'"))
        .unwrap_err()
        .to_string();
    assert!(message.contains("`missing`"), "{message}");
    let condition = node("result.rc == 0 and result.stdout_lines | length > 0");
    assert!(templar.condition(&condition).is_ok());
    let message = templar
        .condition(&node("result.rcc == 0"))
        .unwrap_err()
        .to_string();
    assert!(message.contains("has no `rcc`"), "{message}");
    templar.forget_shapes();
    assert!(templar.render(&node("'{{ x | int }}'")).is_ok());
    assert!(!templar.used_shapes());
    assert!(templar.render(&string("{{ 'a' | int }}")).is_err());
}

#[test]
fn bound_values_are_never_templated_again() {
    let vars = vars("shown: '{{ result.stdout }}'\nsecret: !encrypted x");
    let templar = Templar::new(&vars);
    templar.bind("result", &node("{stdout: '{{ secret }}', rc: 0}"), false);
    let rendered = templar.render(&node("'{{ shown }}'")).unwrap().unwrap();
    assert_eq!(rendered.value, Value::Str("{{ secret }}".to_owned()));
    assert_eq!(rendered.tag, None);
    templar.bind("item", &node("first"), false);
    assert_eq!(
        templar
            .render(&node("'{{ item }}'"))
            .unwrap()
            .unwrap()
            .value,
        Value::Str("first".to_owned())
    );
    templar.bind("item", &node("second"), true);
    let rendered = templar.render(&node("'{{ item }}'")).unwrap().unwrap();
    assert_eq!(rendered.value, Value::Str("second".to_owned()));
    assert_eq!(rendered.tag, Some(Tag::Secret));
}

const NESTED: &str = "system:
  packages: [curl, git]
  password: \"{{ env('EMBER_TEST_NEVER_SET') }}\"
  token: \"{{ env('EMBER_TEST_NEVER_SET', 'fallback') }}\"
nginx:
  vhosts:
    - name: shop
      ssl:
        cert: \"{{ env('EMBER_TEST_NEVER_SET') }}\"
    - name: blog
";

#[test]
fn nested_values_render_only_when_read() {
    let out = render(NESTED, "'{{ system.packages | join(\",\") }}'");
    assert_eq!(out.value, Value::Str("curl,git".to_owned()));
    assert_eq!(out.tag, None);
    let names = render(
        NESTED,
        "'{% for v in nginx.vhosts %}{{ v.name }} {% endfor %}'",
    );
    assert_eq!(names.value, Value::Str("shop blog ".to_owned()));
    assert_eq!(names.tag, None);
    let defined = render(
        NESTED,
        "'{{ nginx is defined and nginx.vhosts is defined }}'",
    );
    assert_eq!(defined.value, Value::Bool(true));
}

#[test]
fn only_reading_a_secret_value_makes_a_result_secret() {
    let token = render(NESTED, "'{{ system.token }}'");
    assert_eq!(token.value, Value::Str("fallback".to_owned()));
    assert_eq!(token.tag, Some(Tag::Secret));
    let mixed = render(NESTED, "'{{ system.packages[0] }}-{{ system.token }}'");
    assert_eq!(mixed.tag, Some(Tag::Secret));
    let whole = error(NESTED, "'{{ system | dict2items | length }}'");
    assert!(whole.contains("EMBER_TEST_NEVER_SET"), "{whole}");
}

#[test]
fn a_missing_nested_key_names_the_keys_there_are() {
    let message = error(NESTED, "'{{ system.pakages }}'");
    assert!(
        message.contains("`system` has no `pakages`; it has `packages`, `password`, `token`"),
        "{message}"
    );
}

#[test]
fn a_nested_value_that_refers_to_itself_is_an_error() {
    let message = error("a:\n  b: \"{{ a.b }}\"\n", "'{{ a.b }}'");
    assert!(message.contains("`a.b` refers to itself"), "{message}");
}

#[test]
fn a_lookup_by_an_unknown_key_is_unknown_at_check_time() {
    let vars = vars("arch: \"{{ {'x86_64': 'amd64'}[facts.architecture] }}\"\n");
    let templar = Templar::new(&vars);
    templar.bind_shape("facts", ember_model::Shape::Unknown);
    let out = templar.render(&node("'{{ arch }}'"));
    assert!(out.is_ok(), "{out:?}");
    assert!(templar.used_shapes());
}

#[test]
fn templates_cannot_include_other_files() {
    let message = error("{}", "\"{% include 'header.j2' %}\"");
    assert!(message.contains("unknown statement include"), "{message}");
    assert!(
        message.contains("cannot read other template files"),
        "{message}"
    );
}

#[test]
fn yaml_filters_write_and_read_values() {
    assert_eq!(
        text(
            "app: {port: 80, hosts: [a, 'b: c'], tls: {}}\n",
            "'{{ app | to_yaml }}'"
        ),
        "port: 80\nhosts:\n  - a\n  - 'b: c'\ntls: {}\n"
    );
    assert_eq!(text("{}", "'{{ \"x\" | to_yaml }}'"), "x\n");
    let out = render("doc: \"a: 1\\nb: [x, y]\\n\"\n", "'{{ doc | from_yaml }}'");
    let Value::Map(entries) = out.value else {
        panic!("not a map: {out:?}");
    };
    assert_eq!(entries["a"].value, Value::Int(1));
    assert!(
        error("doc: \"a: !encrypted x\"\n", "'{{ doc | from_yaml }}'")
            .contains("does not read tags")
    );
}

#[test]
fn regex_findall_returns_matches_or_groups() {
    let vars = "line: 'a=1, b=22, c=333'\n";
    assert_eq!(
        text(
            vars,
            r#"'{{ line | regex_findall("[0-9]+") | join(",") }}'"#
        ),
        "1,22,333"
    );
    assert_eq!(
        text(
            vars,
            r#"'{{ line | regex_findall("([a-z])=") | join(",") }}'"#
        ),
        "a,b,c"
    );
    assert_eq!(
        text(
            vars,
            r#"'{{ line | regex_findall("([a-z])=([0-9]+)") | map("join", ":") | join(",") }}'"#
        ),
        "a:1,b:22,c:333"
    );
}

#[test]
fn hash_and_checksum_give_hex_digests() {
    assert_eq!(
        text("{}", "'{{ \"abc\" | hash(\"md5\") }}'"),
        "900150983cd24fb0d6963f7d28e17f72"
    );
    assert_eq!(
        text("{}", "'{{ \"abc\" | checksum }}'"),
        "a9993e364706816aba3e25717850c26c9cd0d89d"
    );
    assert_eq!(
        text("{}", "'{{ \"abc\" | hash(\"sha256\") }}'"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert!(error("{}", "'{{ \"abc\" | hash(\"crc\") }}'").contains("unknown hash `crc`"));
}

#[test]
fn set_filters_keep_order_and_drop_duplicates() {
    let vars = "a: [1, 2, 2, 3]\nb: [3, 4, 4]\n";
    let joined = |filter: &str| text(vars, &format!("'{{{{ a | {filter}(b) | join(\",\") }}}}'"));
    assert_eq!(joined("union"), "1,2,3,4");
    assert_eq!(joined("intersect"), "3");
    assert_eq!(joined("difference"), "1,2");
    assert_eq!(joined("symmetric_difference"), "1,2,4");
}

#[test]
fn ipaddr_queries_addresses_and_networks() {
    let vars = "nic: 192.168.1.10/24\nv6: 'fd00::1/64'\nmixed: [10.0.0.1, nope, '::1', 8.8.8.8]\n";
    let query = |template: &str| text(vars, &format!("\"{{{{ ({template}) | string }}}}\""));
    assert_eq!(query("nic | ipaddr('address')"), "192.168.1.10");
    assert_eq!(query("nic | ipaddr('network')"), "192.168.1.0");
    assert_eq!(query("nic | ipaddr('netmask')"), "255.255.255.0");
    assert_eq!(query("nic | ipaddr('prefix')"), "24");
    assert_eq!(query("nic | ipaddr('broadcast')"), "192.168.1.255");
    assert_eq!(query("nic | ipaddr('subnet')"), "192.168.1.0/24");
    assert_eq!(query("nic | ipaddr('size')"), "256");
    assert_eq!(query("nic | ipaddr(5)"), "192.168.1.5/24");
    assert_eq!(query("nic | ipaddr(256)"), "False");
    assert_eq!(query("'nope' | ipaddr"), "False");
    assert_eq!(query("v6 | ipaddr('private') | ipv6('address')"), "fd00::1");
    assert_eq!(query("mixed | ipaddr | join(',')"), "10.0.0.1,::1,8.8.8.8");
    assert_eq!(query("mixed | ipv4 | join(',')"), "10.0.0.1,8.8.8.8");
    assert_eq!(query("mixed | ipaddr('public') | join(',')"), "8.8.8.8");
    assert!(error(vars, "'{{ nic | ipaddr(\"host\") }}'").contains("unknown address query `host`"));
}

#[test]
fn json_query_selects_with_jmespath() {
    let vars = "users: [{name: ann, groups: [admin]}, {name: bob, groups: []}]\nadmins: '[?contains(groups, `\"admin\"`)].name'\nbare: '[?contains(groups, `admin`)]'\n";
    assert_eq!(
        text(vars, "\"{{ users | json_query(admins) | join(',') }}\""),
        "ann"
    );
    assert!(error(vars, "\"{{ users | json_query(bare) }}\"").contains("text needs quotes"));
    assert_eq!(
        text(vars, "\"{{ users | json_query('[*].name') | join(',') }}\""),
        "ann,bob"
    );
    assert!(error(vars, "\"{{ users | json_query('[?') }}\"").contains("is not a valid query"));
}
