#![cfg(test)]

use std::fs;

use ember_model::Value;
use ember_playbook::{Error, Playbook, Task, load};

fn site(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    dir
}

fn ok(files: &[(&str, &str)]) -> Playbook {
    let dir = site(files);
    load(&dir.path().join("site.yml")).unwrap()
}

fn err(files: &[(&str, &str)]) -> Error {
    let dir = site(files);
    load(&dir.path().join("site.yml")).unwrap_err()
}

fn modules(tasks: &[Task]) -> Vec<String> {
    let mut out = Vec::new();
    for task in tasks {
        match task {
            Task::Module(task) => out.push(task.module.clone()),
            Task::Block(block) => {
                out.extend(modules(&block.block));
                out.extend(modules(&block.rescue));
                out.extend(modules(&block.always));
            }
        }
    }
    out
}

const ROLE: &[(&str, &str)] = &[
    ("roles/web/defaults/main.yml", "port: 80\n"),
    ("roles/web/vars/main.yml", "user: www\n"),
    (
        "roles/web/tasks/main.yml",
        "- import_tasks: install.yml\n  tags: [web]\n- import_tasks:\n    file: config.yml\n",
    ),
    (
        "roles/web/tasks/install.yml",
        "- name: Install\n  apt: {name: nginx}\n",
    ),
    (
        "roles/web/tasks/config.yml",
        "- template: {src: a.j2, dest: /etc/a}\n  notify: restart web\n",
    ),
    (
        "roles/web/handlers/main.yml",
        "- name: restart web\n  systemd: {name: nginx, state: restarted}\n  listen: web changed\n",
    ),
];

#[test]
fn plays_roles_and_tasks_are_loaded() {
    let mut files = ROLE.to_vec();
    files.push((
        "site.yml",
        "- name: Web\n  hosts: web:db, extra\n  become: true\n  vars: {a: 1}\n  vars_files: [vars/extra.yml]\n  roles:\n    - web\n  tasks:\n    - name: Ping\n      ping:\n    - block:\n        - command: echo hi\n      rescue:\n        - debug: {msg: failed}\n",
    ));
    files.push(("vars/extra.yml", "b: 2\n"));
    let book = ok(&files);
    let play = &book.plays[0];
    assert_eq!(play.name.as_deref(), Some("Web"));
    assert_eq!(play.hosts, ["web", "db", "extra"]);
    assert!(play.keywords.contains_key("become"));
    assert_eq!(play.vars.len(), 2);
    assert_eq!(&*play.vars[1].origin.file, "vars/extra.yml");
    assert_eq!(play.roles.len(), 1);
    let role = &play.roles[0];
    assert_eq!(
        &*role.defaults.as_ref().unwrap().origin.file,
        "roles/web/defaults/main.yml"
    );
    assert_eq!(
        &*role.vars.as_ref().unwrap().origin.file,
        "roles/web/vars/main.yml"
    );
    assert_eq!(modules(&role.tasks), ["apt", "template"]);
    assert_eq!(modules(&play.tasks), ["ping", "command", "debug"]);
    assert_eq!(modules(&role.handlers), ["systemd"]);
    assert!(play.handlers.is_empty());
}

#[test]
fn imported_roles_join_the_play() {
    let mut files = ROLE.to_vec();
    files.push((
        "site.yml",
        "- hosts: all\n  tasks:\n    - import_role: {name: web}\n      when: x\n",
    ));
    let book = ok(&files);
    let play = &book.plays[0];
    assert_eq!(play.roles.len(), 1);
    assert!(play.roles[0].imported);
    assert_eq!(modules(&play.tasks), ["apt", "template"]);
    assert_eq!(modules(&play.roles[0].handlers), ["systemd"]);
}

#[test]
fn import_playbook_inlines_plays() {
    let book = ok(&[
        ("site.yml", "- import_playbook: sub/one.yml\n- hosts: b\n"),
        ("sub/one.yml", "- hosts: a\n"),
    ]);
    let hosts: Vec<&str> = book.plays.iter().map(|p| p.hosts[0].as_str()).collect();
    assert_eq!(hosts, ["a", "b"]);
}

#[test]
fn ansible_module_names_get_a_hint() {
    let error = err(&[(
        "site.yml",
        "- hosts: a\n  tasks:\n    - ansible.builtin.copy: {src: a, dest: b}\n",
    )]);
    assert_eq!(error.message, "invalid module name `ansible.builtin.copy`");
    assert_eq!(
        error.hint.as_deref(),
        Some("built-in modules have bare names: write `copy`")
    );
    assert_eq!(error.origin.to_string(), "site.yml:3:29");
}

#[test]
fn namespaced_modules_are_accepted() {
    let book = ok(&[(
        "site.yml",
        "- hosts: a\n  tasks:\n    - mysql.user: {name: app}\n",
    )]);
    assert_eq!(modules(&book.plays[0].tasks), ["mysql.user"]);
    let error = err(&[(
        "site.yml",
        "- hosts: a\n  tasks:\n    - community.mysql.mysql_user: {}\n",
    )]);
    assert_eq!(
        error.hint.as_deref(),
        Some("module names are `name` or `namespace.name`")
    );
}

#[test]
fn unsupported_keywords_get_hints() {
    for (key, hint) in [
        (
            "no_log: true",
            "use `secret: true` to keep a task's output out of logs",
        ),
        ("with_items: [a]", "use loop"),
        ("include_tasks: x.yml", "use import_tasks"),
    ] {
        let source = format!("- hosts: a\n  tasks:\n    - command: echo\n      {key}\n");
        let error = err(&[("site.yml", &source)]);
        assert_eq!(error.hint.as_deref(), Some(hint), "{key}");
    }
    let error = err(&[("site.yml", "- hosts: a\n  gather_facts: false\n")]);
    assert_eq!(
        error.hint.as_deref(),
        Some("facts are gathered automatically when a play uses them")
    );
}

#[test]
fn misspelled_keywords_are_caught() {
    let error = err(&[(
        "site.yml",
        "- hosts: a\n  tasks:\n    - command: echo\n      notfy: x\n",
    )]);
    assert_eq!(
        error.message,
        "this task has more than one module: command, notfy"
    );
    let error = err(&[("site.yml", "- hosts: a\n  taks: []\n")]);
    assert_eq!(error.message, "unknown key `taks` in a play");
}

#[test]
fn a_task_needs_a_module() {
    let error = err(&[("site.yml", "- hosts: a\n  tasks:\n    - name: nothing\n")]);
    assert_eq!(error.message, "this task has no module");
}

#[test]
fn listen_is_only_for_handlers() {
    let error = err(&[(
        "site.yml",
        "- hosts: a\n  tasks:\n    - command: echo\n      listen: x\n",
    )]);
    assert_eq!(
        error.message,
        "this task has more than one module: command, listen"
    );
}

#[test]
fn a_play_needs_hosts() {
    assert_eq!(
        err(&[("site.yml", "- name: x\n")]).message,
        "a play needs `hosts`"
    );
}

#[test]
fn missing_role_names_the_place_looked() {
    let error = err(&[("site.yml", "- hosts: a\n  roles: [nope]\n")]);
    assert_eq!(error.message, "role `nope` not found");
    assert_eq!(error.hint.as_deref(), Some("looked in roles/nope"));
}

#[test]
fn import_cycles_are_rejected() {
    let error = err(&[
        (
            "site.yml",
            "- hosts: a\n  tasks:\n    - import_tasks: a.yml\n",
        ),
        ("a.yml", "- import_tasks: b.yml\n"),
        ("b.yml", "- import_tasks: a.yml\n"),
    ]);
    assert_eq!(error.message, "`a.yml` imports itself");
}

#[test]
fn role_params_are_kept() {
    let mut files = ROLE.to_vec();
    files.push((
        "site.yml",
        "- hosts: a\n  roles:\n    - role: web\n      vars: {port: 81}\n      tags: [w]\n",
    ));
    let book = ok(&files);
    let role = &book.plays[0].roles[0];
    let Value::Map(params) = &role.params.as_ref().unwrap().value else {
        panic!()
    };
    assert_eq!(params.get("port").unwrap().value, Value::Int(81));
    assert!(role.keywords.contains_key("tags"));
}

#[test]
fn needs_are_read() {
    let book = ok(&[(
        "site.yml",
        "- name: a\n  hosts: x\n- name: b\n  hosts: y\n  needs: [a]\n- hosts: z\n  needs: []\n",
    )]);
    assert_eq!(book.plays[0].needs, None);
    let needs = book.plays[1].needs.as_ref().unwrap();
    assert_eq!(needs.len(), 1);
    assert_eq!(needs[0].0, "a");
    assert_eq!(needs[0].1.to_string(), "site.yml:5:11");
    assert!(book.plays[2].needs.as_ref().unwrap().is_empty());
}
