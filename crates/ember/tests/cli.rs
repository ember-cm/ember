#![cfg(test)]

use std::path::PathBuf;
use std::process::{Command, Output};

use ember_model::Value;

fn fixture(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/site")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

fn inventory() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/site/hosts.yml")
}

fn ember(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ember"))
        .arg("-i")
        .arg(inventory())
        .args(args)
        .output()
        .unwrap()
}

fn stdout(args: &[&str]) -> String {
    let output = ember(args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn stderr(args: &[&str]) -> String {
    let output = ember(args);
    assert!(!output.status.success());
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn vars_prints_the_merged_variables() {
    let out = stdout(&["vars", "--host", "web1.example.com"]);
    assert!(out.starts_with(
        "app:\n  port: 8080\n  user: www\n  tls:\n    enabled: true\nssh_keys:\n  - ops\n  - deploy\nusers:\n  - name: alice\n    groups:\n      - sudo\n      - web\ndb_password: <secret>\n"
    ), "{out}");
}

#[test]
fn vars_output_reads_back_to_the_same_values() {
    let out = stdout(&["vars", "--host", "web1.example.com"]);
    let node = ember_yaml::load(&out, "out.yml").unwrap();
    let Value::Map(vars) = node.value else {
        panic!()
    };
    let Value::List(quirks) = &vars.get("quirks").unwrap().value else {
        panic!()
    };
    let texts: Vec<Value> = quirks.iter().map(|n| n.value.clone()).collect();
    let expected: Vec<Value> = [
        "yes",
        "0644",
        "a: b",
        "",
        " x",
        "two\nlines",
        "it's",
        "1e3",
        "-1",
        "#tag",
    ]
    .iter()
    .map(|s| Value::Str((*s).to_owned()))
    .collect();
    assert_eq!(texts, expected);
    assert_eq!(
        vars.get("motd").unwrap().value,
        Value::Str("Welcome to {{ inventory_hostname }}".into())
    );
}

#[test]
fn secrets_are_never_printed() {
    let out = stdout(&["vars", "--host", "web1.example.com"]);
    assert!(!out.contains("age1"));
    let out = stdout(&["explain", "db_password", "--host", "web1.example.com"]);
    assert!(!out.contains("age1"));
    assert!(out.starts_with("db_password: <secret>"));
}

#[test]
fn explain_shows_where_each_part_comes_from() {
    assert_eq!(
        stdout(&["explain", "app", "--host", "web1.example.com"]),
        "app:               # host_vars/web1.example.com.yml:2:3\n  port: 8080       # host_vars/web1.example.com.yml:2:9\n  user: www        # group_vars/all/main.yml:3:9\n  tls:             # group_vars/web.yml:2:8\n    enabled: true  # group_vars/web.yml:2:18\n"
    );
}

#[test]
fn explain_follows_dotted_paths_into_lists() {
    assert_eq!(
        stdout(&["explain", "users.0.groups", "--host", "web1.example.com"]),
        "users.0.groups:  # host_vars/web1.example.com.yml:4:27\n  - sudo         # group_vars/all/main.yml:7:36\n  - web          # host_vars/web1.example.com.yml:4:28\n"
    );
}

#[test]
fn unknown_variable_and_host_are_errors() {
    assert_eq!(
        stderr(&["explain", "nope", "--host", "web1.example.com"]),
        "error: `nope` is not defined for host `web1.example.com`\n"
    );
    assert_eq!(
        stderr(&["vars", "--host", "nope"]),
        "error: host `nope` is not in the inventory\n"
    );
}

#[test]
fn playbook_adds_role_defaults_below_and_play_and_role_vars_above_the_inventory() {
    let playbook = fixture("web.yml");
    let out = stdout(&[
        "vars",
        "--host",
        "web1.example.com",
        "--playbook",
        &playbook,
    ]);
    assert!(
        out.starts_with("app:\n  port: 8080\n  workers: 4\n  user: www\n  tls:\n    enabled: true\nweb_packages:\n  - nginx\n  - certbot\n"),
        "{out}"
    );
    assert!(out.contains("\nweb_user: www-data\n"), "{out}");
}

#[test]
fn explain_names_role_defaults() {
    let playbook = fixture("web.yml");
    let out = stdout(&[
        "explain",
        "app.workers",
        "--host",
        "web1.example.com",
        "--playbook",
        &playbook,
    ]);
    assert_eq!(out, "app.workers: 4  # roles/web/defaults/main.yml:3:12\n");
}

#[test]
fn several_plays_need_a_choice() {
    let playbook = fixture("two.yml");
    let error = stderr(&[
        "vars",
        "--host",
        "web1.example.com",
        "--playbook",
        &playbook,
    ]);
    assert!(
        error.contains("run on host `web1.example.com`: First, Second"),
        "{error}"
    );
    assert!(error.contains("choose one with --play <name>"), "{error}");
    let out = stdout(&[
        "vars",
        "--host",
        "web1.example.com",
        "--playbook",
        &playbook,
        "--play",
        "Second",
    ]);
    assert!(out.contains("second: true"));
}

#[test]
fn render_fills_in_templates_and_built_in_variables() {
    let out = stdout(&[
        "vars",
        "--host",
        "web1.example.com",
        "--playbook",
        &fixture("render.yml"),
        "--render",
    ]);
    let dir = PathBuf::from(fixture("render.yml"));
    let dir = dir.parent().unwrap().to_string_lossy().into_owned();
    assert!(out.contains(&format!("where: {dir}\n")), "{out}");
    assert!(out.contains("short: web1\n"), "{out}");
    assert!(out.contains("member:\n  - web\n"), "{out}");
    assert!(out.contains("fleet:\n  - web1.example.com\n"), "{out}");
    assert!(out.contains("dsn: <secret>\n"), "{out}");
    assert!(out.contains("port_text: port 8080\n"), "{out}");
    assert!(out.contains("motd: Welcome to web1.example.com\n"), "{out}");
    assert!(!out.contains("age1"), "{out}");
}

#[test]
fn render_reports_each_variable_it_cannot_render() {
    let output = ember(&[
        "vars",
        "--host",
        "web1.example.com",
        "--playbook",
        &fixture("broken.yml"),
        "--render",
    ]);
    assert!(!output.status.success());
    let out = String::from_utf8(output.stdout).unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    assert!(out.contains("fine: 8080\n"), "{out}");
    assert!(err.contains("`broken` could not be rendered"), "{err}");
    assert!(err.contains("`nope`"), "{err}");
    assert!(!err.contains("`fine`"), "{err}");
}

#[test]
fn built_in_variables_cannot_be_defined() {
    let err = stderr(&[
        "vars",
        "--host",
        "web1.example.com",
        "--playbook",
        &fixture("reserved.yml"),
    ]);
    assert!(
        err.contains("`inventory_hostname` is set by Ember"),
        "{err}"
    );
    assert!(err.contains("reserved.yml:4:"), "{err}");
}

#[test]
fn playbook_dir_works_for_a_relative_playbook_path() {
    let dir = PathBuf::from(fixture("render.yml"));
    let dir = dir.parent().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ember"))
        .current_dir(dir)
        .args([
            "-i",
            "hosts.yml",
            "vars",
            "--host",
            "web1.example.com",
            "--playbook",
            "render.yml",
            "--render",
        ])
        .output()
        .unwrap();
    let out = String::from_utf8(output.stdout).unwrap();
    assert!(
        out.contains(&format!("where: {}\n", dir.display())),
        "{out}"
    );
}
