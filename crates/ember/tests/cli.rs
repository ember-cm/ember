#![cfg(test)]

use std::path::{Path, PathBuf};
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
fn a_role_adds_its_defaults_below_and_its_vars_above_the_inventory() {
    let playbook = fixture("web.yml");
    let play = stdout(&[
        "vars",
        "--host",
        "web1.example.com",
        "--playbook",
        &playbook,
    ]);
    assert!(!play.contains("web_user"), "{play}");
    assert!(!play.contains("workers"), "{play}");
    let out = stdout(&[
        "vars",
        "--host",
        "web1.example.com",
        "--playbook",
        &playbook,
        "--role",
        "web",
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
        "--role",
        "web",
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

#[test]
fn ping_reports_every_wrong_connection_setting_before_connecting() {
    let output = Command::new(env!("CARGO_BIN_EXE_ember"))
        .args(["-i", &fixture("../conn/hosts.yml"), "ping", "all"])
        .env("EMBER_AGENT_DIR", "/nonexistent")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let err = String::from_utf8(output.stderr).unwrap();
    assert!(err.contains("a.example.com.yml:2:9"), "{err}");
    assert!(err.contains("write 22 without quotes"), "{err}");
    assert!(
        err.contains("b.example.com.yml:2:9: unknown connection setting `hots`"),
        "{err}"
    );
    assert!(!err.contains("agent"), "{err}");
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn ping_reaches_the_lab_through_the_inventory() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let agent = root.join("target/x86_64-unknown-linux-musl/debug/ember-agent");
    assert!(
        agent.is_file(),
        "build it first: cargo build -p ember-agent --target x86_64-unknown-linux-musl"
    );
    let agents = tempfile::tempdir().unwrap();
    std::fs::copy(&agent, agents.path().join("ember-agent-x86_64")).unwrap();
    let site = tempfile::tempdir().unwrap();
    std::fs::create_dir(site.path().join("host_vars")).unwrap();
    std::fs::write(site.path().join("hosts.yml"), "all:\n  hosts:\n    lab:\n").unwrap();
    std::fs::write(
        site.path().join("ember.yml"),
        "id: 00000000-0000-4000-8000-1ab000000000\n",
    )
    .unwrap();
    let config = root.join("lab/.state/ssh_config").canonicalize().unwrap();
    std::fs::write(
        site.path().join("host_vars/lab.yml"),
        format!(
            "lab_name: ember-target\nconnection:\n  host: '{{{{ lab_name }}}}'\n  ssh_options: [-F, '{}']\n",
            config.display()
        ),
    )
    .unwrap();
    let ping = || {
        let output = Command::new(env!("CARGO_BIN_EXE_ember"))
            .arg("-i")
            .arg(site.path().join("hosts.yml"))
            .args(["ping", "lab"])
            .env("EMBER_AGENT_DIR", agents.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let first = ping();
    assert!(first.starts_with("lab: ok, agent "), "{first}");
    let second = ping();
    assert!(!second.contains("(uploaded)"), "{second}");
}

#[test]
fn package_readmes_match_their_manifests() {
    let modules = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../modules");
    let mut checked = 0;
    for entry in std::fs::read_dir(&modules).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.join("module.yml").is_file() {
            continue;
        }
        let output = ember(&["package", "docs", "--check", dir.to_str().unwrap()]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        checked += 1;
    }
    assert!(checked >= 8, "{checked}");
}

#[test]
fn check_accepts_a_valid_playbook() {
    let out = stdout(&["check", &fixture("check_ok.yml")]);
    assert!(out.ends_with(": ok, 1 plays, 2 tasks, 1 hosts\n"), "{out}");
}

#[test]
fn check_reports_every_problem_before_anything_runs() {
    let err = stderr(&["check", &fixture("check_bad.yml")]);
    let expected = [
        "check_bad.yml:6:15: no handler answers to `restart`",
        "unknown module `comand`",
        "did you mean `command`?",
        "check_bad.yml:9:15: `path` must be absolute, not `x`",
        "module `mysql.user` is external",
        "check_bad.yml:12:16: a value is undefined",
        "not defined: `missing`",
        "on: web1.example.com",
        "check_bad.yml:13:16: `cmd` contains a secret",
        "`command` has no argument `chdri`",
        "`|` is shell syntax",
        "check_bad.yml:20:15: `mode` must be quoted",
        "check_bad.yml:21:3: `nosuchgroup` in `hosts` matches no host or group",
        "10 problems found; nothing was run",
    ];
    let mut at = 0;
    for text in expected {
        let found = err[at..].find(text);
        assert!(found.is_some(), "missing {text:?} in order in:\n{err}");
        at += found.unwrap_or(0);
    }
}

struct Site {
    dir: tempfile::TempDir,
    cache: tempfile::TempDir,
    state: PathBuf,
}

static PROJECTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Site {
    fn new(playbook: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("group_vars")).unwrap();
        std::fs::create_dir(root.join("out")).unwrap();
        std::fs::write(
            root.join("hosts.yml"),
            "all:\n  hosts:\n    one:\n    two:\n",
        )
        .unwrap();
        std::fs::write(
            root.join("group_vars/all.yml"),
            format!(
                "connection:\n  type: local\nout: '{}'\n",
                root.join("out").display()
            ),
        )
        .unwrap();
        std::fs::write(root.join("site.yml"), playbook).unwrap();
        let number = PROJECTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::fs::write(
            root.join("ember.yml"),
            format!("id: 00000000-0000-4000-8000-{number:012x}\n"),
        )
        .unwrap();
        let cache = tempfile::tempdir().unwrap();
        let state = cache.path().join("state");
        Self { dir, cache, state }
    }

    fn run(&self) -> (bool, String, String) {
        self.run_with(&[])
    }

    fn run_with(&self, flags: &[&str]) -> (bool, String, String) {
        self.run_playbook("site.yml", flags)
    }

    fn run_playbook(&self, playbook: &str, flags: &[&str]) -> (bool, String, String) {
        let mut all = vec!["-v"];
        all.extend_from_slice(flags);
        self.run_raw(playbook, &all, None)
    }

    fn run_raw(
        &self,
        playbook: &str,
        flags: &[&str],
        input: Option<&str>,
    ) -> (bool, String, String) {
        use std::io::Write;
        let agents = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug");
        assert!(
            agents.join("ember-agent").is_file(),
            "build the agent first: cargo build -p ember-agent"
        );
        let mut child = Command::new(env!("CARGO_BIN_EXE_ember"))
            .arg("-i")
            .arg(self.dir.path().join("hosts.yml"))
            .arg("run")
            .arg(self.dir.path().join(playbook))
            .args(flags)
            .env("EMBER_AGENT_DIR", agents)
            .env("EMBER_AGE_IDENTITY", self.identity())
            .env("XDG_CACHE_HOME", self.cache.path())
            .env("XDG_STATE_HOME", &self.state)
            .env("LANG", "C.UTF-8")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        if let Some(input) = input {
            stdin.write_all(input.as_bytes()).unwrap();
        }
        drop(stdin);
        let output = child.wait_with_output().unwrap();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    fn identity(&self) -> PathBuf {
        self.cache.path().join("keys.txt")
    }

    fn encrypted(&self, plain: &str) -> String {
        use age::secrecy::ExposeSecret;
        if !self.identity().is_file() {
            let identity = age::pq::Identity::generate();
            std::fs::write(self.identity(), identity.to_string().expose_secret()).unwrap();
            let recipient = identity.to_public().to_string();
            let (ok, stdout, stderr) = self.ember(&["secrets", "init", "-r", &recipient], "");
            assert!(ok, "{stdout}{stderr}");
        }
        let (ok, sealed, stderr) = self.ember(&["encrypt"], plain);
        assert!(ok, "{sealed}{stderr}");
        sealed
    }

    fn ember(&self, args: &[&str], input: &str) -> (bool, String, String) {
        self.ember_with(args, input, &[])
    }

    fn ember_with(
        &self,
        args: &[&str],
        input: &str,
        envs: &[(&str, &str)],
    ) -> (bool, String, String) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ember"))
            .args(args)
            .envs(envs.iter().copied())
            .current_dir(self.dir.path())
            .env("EMBER_AGE_IDENTITY", self.identity())
            .env("LANG", "C.UTF-8")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), input.as_bytes()).unwrap();
        let output = child.wait_with_output().unwrap();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    fn made(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.dir.path().join("out"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

#[test]
fn environments_share_the_project_vars_and_override_them() {
    let site = Site::new("- hosts: web\n  tasks:\n    - debug:\n        msg: '{{ port }}'\n");
    let root = site.dir.path();
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("group_vars/web.yml", "port: 80\nmotd: shared\n");
    write("host_vars/one.yml", "role: shared\n");
    write("inventories/prod/hosts.yml", "web:\n  hosts:\n    one:\n");
    write("inventories/prod/group_vars/all.yml", "port: 443\n");
    write("inventories/dev/hosts.yml", "web:\n  hosts:\n    one:\n");
    let explain = |inventory: &str, name: &str| {
        let (ok, stdout, stderr) =
            site.ember(&["-i", inventory, "explain", name, "--host", "one"], "");
        assert!(ok, "{stdout}{stderr}");
        stdout
    };
    assert_eq!(
        explain("inventories/prod", "port"),
        "port: 443  # inventories/prod/group_vars/all.yml:1:7\n"
    );
    assert_eq!(
        explain("inventories/dev/hosts.yml", "port"),
        "port: 80  # group_vars/web.yml:1:7\n"
    );
    assert_eq!(
        explain("inventories/prod", "role"),
        "role: shared  # host_vars/one.yml:1:7\n"
    );
    let (ok, stdout, stderr) = site.ember(&["-i", "inventories/prod", "check", "site.yml"], "");
    assert!(ok && stdout.contains("1 hosts"), "{stdout}{stderr}");
    let (ok, _, stderr) = site.ember(&["-i", "inventories/test", "check", "site.yml"], "");
    assert!(
        !ok && stderr.contains("cannot read the inventory `inventories/test`"),
        "{stderr}"
    );
}

#[test]
fn encrypted_values_open_with_the_project_key_only_when_running() {
    use age::secrecy::ExposeSecret;
    let site = Site::new(
        "- hosts: one
  tasks:
    - copy:
        dest: '{{ out }}/password'
        content: '{{ password }}'
",
    );
    let (ok, stdout, stderr) = site.ember(&["encrypt"], "x");
    assert!(
        !ok && stderr.contains("has no `secrets`"),
        "{stdout}{stderr}"
    );
    let mine = age::pq::Identity::generate();
    let theirs = age::pq::Identity::generate();
    let recipient = |identity: &age::pq::Identity| identity.to_public().to_string();
    std::fs::write(site.identity(), mine.to_string().expose_secret()).unwrap();
    let (ok, stdout, stderr) = site.ember(&["secrets", "init", "-r", &recipient(&mine)], "");
    assert!(ok, "{stdout}{stderr}");
    let (ok, again, stderr) = site.ember(&["secrets", "init", "-r", &recipient(&mine)], "");
    assert!(
        !ok && stderr.contains("already has a project key"),
        "{again}{stderr}"
    );
    let envs = [("EMBER_TEST_ONE", "first"), ("EMBER_TEST_TWO", "second")];
    let (ok, lines, stderr) = site.ember_with(
        &["encrypt", "--env", "EMBER_TEST_ONE,EMBER_TEST_TWO"],
        "",
        &envs,
    );
    assert!(ok, "{lines}{stderr}");
    let names: Vec<&str> = lines
        .lines()
        .filter_map(|line| line.split(": !encrypted ").next())
        .collect();
    assert_eq!(names, ["EMBER_TEST_ONE", "EMBER_TEST_TWO"], "{lines}");
    assert!(
        !lines.contains("first") && !lines.contains("second"),
        "{lines}"
    );
    let (ok, _, stderr) = site.ember(&["encrypt", "--env", "EMBER_TEST_UNSET"], "");
    assert!(
        !ok && stderr.contains("`EMBER_TEST_UNSET` is not set"),
        "{stderr}"
    );
    let (ok, sealed, stderr) = site.ember(&["encrypt"], "{{ not a template }}\n");
    assert!(ok && sealed.starts_with("!encrypted "), "{sealed}{stderr}");
    assert!(!sealed.contains("template"), "{sealed}");
    let vars = site.dir.path().join("group_vars/all.yml");
    let mut text = std::fs::read_to_string(&vars).unwrap();
    text.push_str(&format!("password: {sealed}"));
    std::fs::write(&vars, &text).unwrap();
    std::fs::remove_file(site.identity()).unwrap();
    let (ok, stdout, stderr) = site.ember(&["-i", "hosts.yml", "check", "site.yml"], "");
    assert!(ok, "{stdout}{stderr}");
    let (ok, stdout, stderr) = site.run();
    assert!(
        !ok && stderr.contains("no age identity at"),
        "{stdout}{stderr}"
    );
    std::fs::write(site.identity(), mine.to_string().expose_secret()).unwrap();
    let (ok, stdout, stderr) = site.run();
    assert!(ok, "{stdout}{stderr}");
    assert!(!stdout.contains("not a template"), "{stdout}");
    let written = site.dir.path().join("out/password");
    assert_eq!(
        std::fs::read_to_string(&written).unwrap(),
        "{{ not a template }}"
    );
    let (ok, stdout, stderr) =
        site.ember(&["secrets", "recipients", "-r", &recipient(&theirs)], "");
    assert!(ok, "{stdout}{stderr}");
    let (_, listed, _) = site.ember(&["secrets", "recipients"], "");
    assert_eq!(listed, format!("{}\n", recipient(&theirs)));
    std::fs::remove_file(&written).unwrap();
    let (ok, stdout, stderr) = site.run();
    assert!(
        !ok && stderr.contains("can open the project key"),
        "{stdout}{stderr}"
    );
    std::fs::write(site.identity(), theirs.to_string().expose_secret()).unwrap();
    let (ok, stdout, stderr) = site.run();
    assert!(ok, "{stdout}{stderr}");
    let check = |playbook: &str, unlock: bool| {
        let mut args = vec!["-i", "hosts.yml", "check", playbook];
        if unlock {
            args.push("--unlock");
        }
        site.ember(&args, "")
    };
    let (ok, stdout, stderr) = check("site.yml", true);
    assert!(ok, "{stdout}{stderr}");
    write(
        site.dir.path(),
        "leak.yml",
        "- hosts: one\n  tasks:\n    - command: \"echo {{ password }}\"\n",
    );
    for unlock in [false, true] {
        let (ok, stdout, stderr) = check("leak.yml", unlock);
        assert!(
            !ok && stderr.contains("contains a secret, and command lines are visible"),
            "{stdout}{stderr}"
        );
    }
    text.push_str("broken: !encrypted c2VjcmV0\n");
    std::fs::write(&vars, &text).unwrap();
    let (ok, stdout, stderr) = site.ember(&["-i", "hosts.yml", "check", "site.yml"], "");
    assert!(
        !ok && stderr.contains("this is not an encrypted value"),
        "{stdout}{stderr}"
    );
}

#[test]
fn wait_for_waits_for_a_file_on_the_host() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - shell: (sleep 1; echo ready > {{ out }}/flag) > /dev/null 2>&1 &
    - wait_for:
        path: '{{ out }}/flag'
        search_regex: '^(r\\w+)'
        timeout: 10
      register: waited
    - copy:
        content: '{{ waited.match_groups[0] }}'
        dest: '{{ out }}/seen'
",
    );
    let (ok, stdout, stderr) = site.run();
    assert!(ok, "{stdout}{stderr}");
    let seen = std::fs::read_to_string(site.dir.path().join("out/seen")).unwrap();
    assert_eq!(seen, "ready");
}

#[test]
fn pause_waits_once_for_all_hosts() {
    let site = Site::new(
        "- hosts: one:two
  vars:
    wait: 1
  tasks:
    - pause:
        seconds: '{{ wait }}'
      register: paused
    - copy:
        content: '{{ paused.elapsed | string }}'
        dest: '{{ out }}/{{ inventory_hostname }}'
",
    );
    let (ok, stdout, stderr) = site.run_with(&["--check"]);
    assert!(ok, "{stdout}{stderr}");
    assert!(
        stdout.contains("  one  ok: check mode does not wait 1 s\n"),
        "{stdout}"
    );
    let (ok, stdout, stderr) = site.run();
    assert!(ok, "{stdout}{stderr}");
    let read =
        |name: &str| std::fs::read_to_string(site.dir.path().join("out").join(name)).unwrap();
    assert_eq!((read("one").as_str(), read("two").as_str()), ("1", "1"));
    for (args, expected) in [
        ("prompt: go on?", "`pause` cannot ask for input yet"),
        ("seconds: 1\n        minutes: 1", "not both"),
        (
            "seconds: -1",
            "`seconds` must be a whole number of at most one day",
        ),
        (
            "minutes: 2000",
            "`minutes` must be a whole number of at most one day",
        ),
    ] {
        std::fs::write(
            site.dir.path().join("site.yml"),
            format!("- hosts: one\n  tasks:\n    - pause:\n        {args}\n"),
        )
        .unwrap();
        let (ok, _, stderr) = site.run();
        assert!(!ok && stderr.contains(expected), "{stderr}");
    }
}

#[test]
fn lineinfile_sets_a_line_once() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - lineinfile:
        path: '{{ out }}/sshd_config'
        regexp: '^#?PermitRootLogin'
        line: PermitRootLogin no
",
    );
    let conf = site.dir.path().join("out/sshd_config");
    std::fs::write(&conf, "#PermitRootLogin yes\nUsePAM yes\n").unwrap();
    let (ok, stdout, stderr) = site.run();
    assert!(ok && stdout.contains("changed 1"), "{stdout}{stderr}");
    assert_eq!(
        std::fs::read_to_string(&conf).unwrap(),
        "PermitRootLogin no\nUsePAM yes\n"
    );
    let (ok, stdout, stderr) = site.run();
    assert!(ok && stdout.contains("changed 0"), "{stdout}{stderr}");
}

#[test]
fn include_vars_reads_a_role_vars_file_or_one_beside_the_tasks() {
    let site = Site::new(
        "- hosts: one
  roles:
    - web
  tasks:
    - include_vars:
        file: extra.yml
        name: extra
    - copy:
        content: '{{ greeting }} {{ extra.port }}'
        dest: '{{ out }}/said'
",
    );
    write(
        site.dir.path(),
        "roles/web/tasks/main.yml",
        "- include_vars: debian.yml\n- copy:\n    content: '{{ greeting }}'\n    dest: '{{ out }}/role'\n",
    );
    write(
        site.dir.path(),
        "roles/web/vars/debian.yml",
        "greeting: hello from {{ inventory_hostname }}\n",
    );
    write(site.dir.path(), "extra.yml", "port: 8080\n");
    let (ok, stdout, stderr) = site.run();
    assert!(ok, "{stdout}{stderr}");
    let read =
        |name: &str| std::fs::read_to_string(site.dir.path().join("out").join(name)).unwrap();
    assert_eq!(read("role"), "hello from one");
    assert_eq!(read("said"), "hello from one 8080");
    for (task, expected) in [
        (
            "include_vars: '{{ inventory_hostname }}.yml'",
            "the file of `include_vars` cannot use templates",
        ),
        ("include_vars: missing.yml", "cannot read `missing.yml`"),
    ] {
        std::fs::write(
            site.dir.path().join("site.yml"),
            format!("- hosts: one\n  tasks:\n    - {task}\n"),
        )
        .unwrap();
        let (ok, _, stderr) = site.run();
        assert!(!ok && stderr.contains(expected), "{stderr}");
    }
}

#[test]
fn meta_ends_the_play_for_one_host_or_for_all() {
    let site = Site::new(
        "- hosts: all
  tasks:
    - meta: noop
    - meta: end_host
      when: inventory_hostname == 'one'
    - command:
        argv: [touch, '{{ out }}/first-{{ inventory_hostname }}']
      notify: later
    - meta: end_play
    - command:
        argv: [touch, '{{ out }}/never-{{ inventory_hostname }}']
  handlers:
    - name: later
      command:
        argv: [touch, '{{ out }}/handler-{{ inventory_hostname }}']
- hosts: all
  tasks:
    - command:
        argv: [touch, '{{ out }}/second-{{ inventory_hostname }}']
",
    );
    let (ok, stdout, stderr) = site.run();
    assert!(ok, "{stdout}{stderr}");
    assert_eq!(
        site.made(),
        ["first-two", "second-one", "second-two"],
        "{stdout}"
    );
    std::fs::write(
        site.dir.path().join("site.yml"),
        "- hosts: one\n  tasks:\n    - meta: end_batch\n",
    )
    .unwrap();
    let (ok, _, stderr) = site.run();
    assert!(
        !ok && stderr.contains("`meta: end_batch` is not supported yet"),
        "{stderr}"
    );
}

#[test]
fn delegated_tasks_use_the_other_host_and_run_once_shares_its_result() {
    let site = Site::new(
        "- hosts: one:two
  tasks:
    - shell: echo $PPID > {{ out }}/{{ inventory_hostname }}-own
    - shell: echo $PPID > {{ out }}/{{ inventory_hostname }}-delegated
      delegate_to: \"{{ 'thr' ~ 'ee' }}\"
    - block:
        - shell: echo {{ inventory_hostname }} >> {{ out }}/ran
        - command: echo {{ inventory_hostname }}
          register: once
      run_once: true
    - copy:
        content: '{{ once.stdout }}'
        dest: '{{ out }}/{{ inventory_hostname }}-once'
",
    );
    write(
        site.dir.path(),
        "hosts.yml",
        "all:\n  hosts:\n    one:\n    two:\n    three:\n",
    );
    let (ok, stdout, stderr) = site.run();
    assert!(ok, "{stdout}{stderr}");
    let read =
        |name: &str| std::fs::read_to_string(site.dir.path().join("out").join(name)).unwrap();
    assert_eq!(read("one-delegated"), read("two-delegated"));
    assert_ne!(read("one-delegated"), read("one-own"));
    assert_ne!(read("two-delegated"), read("two-own"));
    assert_eq!(read("ran"), "one\n");
    assert_eq!(read("one-once"), "one");
    assert_eq!(read("two-once"), "one");
    assert!(!stdout.contains("  three"), "{stdout}");
    for (target, expected) in [
        (
            "thre",
            "`thre` in `delegate_to` is not a host in the inventory\n  hint: did you mean `three`?",
        ),
        (
            "'{{ found.stdout }}'",
            "`delegate_to` must be known before the run",
        ),
    ] {
        std::fs::write(
            site.dir.path().join("site.yml"),
            format!(
                "- hosts: one\n  tasks:\n    - command: echo three\n      register: found\n    - command: echo\n      delegate_to: {target}\n"
            ),
        )
        .unwrap();
        let (ok, _, stderr) = site.run();
        assert!(!ok && stderr.contains(expected), "{stderr}");
    }
}

#[test]
fn blocks_tasks_and_imports_bring_their_own_vars() {
    let site = Site::new(
        "- hosts: one
  vars:
    greeting: hello
    nested: {a: 1, b: 2}
  tasks:
    - block:
        - shell: echo '{{ greeting }} {{ nested.a }}{{ nested.b }}' > {{ out }}/inner
          vars:
            who: task
            nested: {b: 3}
      vars:
        who: block
        greeting: '{{ who }} says hi'
    - shell: echo '{{ greeting }}' > {{ out }}/after
    - import_tasks: more.yml
      vars:
        greeting: imported
    - set_fact:
        who: fact
    - shell: echo '{{ who }}' > {{ out }}/fact
      vars:
        who: task
",
    );
    write(
        site.dir.path(),
        "more.yml",
        "- shell: echo '{{ greeting }}' > {{ out }}/imported\n",
    );
    let (ok, stdout, stderr) = site.run();
    assert!(ok, "{stdout}{stderr}");
    let read =
        |name: &str| std::fs::read_to_string(site.dir.path().join("out").join(name)).unwrap();
    assert_eq!(read("inner"), "task says hi 13\n");
    assert_eq!(read("after"), "hello\n");
    assert_eq!(read("imported"), "imported\n");
    assert_eq!(read("fact"), "fact\n");
    for (vars, expected) in [
        ("[a]", "`vars` must be a map of variable names and values"),
        (
            "{inventory_hostname: x}",
            "`inventory_hostname` is set by Ember and cannot be defined",
        ),
    ] {
        std::fs::write(
            site.dir.path().join("site.yml"),
            format!("- hosts: one\n  tasks:\n    - command: echo\n      vars: {vars}\n"),
        )
        .unwrap();
        let (ok, _, stderr) = site.run();
        assert!(!ok && stderr.contains(expected), "{stderr}");
    }
}

#[test]
fn loop_items_are_sent_together_and_keep_their_order() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - copy:
        content: \"{{ item }} {{ range(1500) | join(',') }}\"
        dest: '{{ out }}/{{ item }}'
      loop: '{{ range(12) | list }}'
      when: item != 3
      changed_when: item != 5
      register: copied
    - assert:
        that:
          - copied.results | length == 12
          - copied.results[3].skipped
          - not copied.results[5].changed
          - copied.results | map(attribute='item') | list == range(12) | list
",
    );
    let (ok, stdout, stderr) = site.run();
    assert!(ok, "{stdout}{stderr}");
    let mut made = site.made();
    made.sort_by_key(|name| name.parse::<u32>().unwrap());
    assert_eq!(
        made,
        ["0", "1", "2", "4", "5", "6", "7", "8", "9", "10", "11"]
    );
    for name in &made {
        let text = std::fs::read_to_string(site.dir.path().join("out").join(name)).unwrap();
        assert!(text.starts_with(&format!("{name} 0,1,2,")), "{name}");
    }
    std::fs::write(
        site.dir.path().join("site.yml"),
        std::fs::read_to_string(site.dir.path().join("site.yml"))
            .unwrap()
            .replace("      changed_when: item != 5\n", ""),
    )
    .unwrap();
    let (ok, stdout, stderr) = site.run();
    assert!(ok, "{stdout}{stderr}");
    assert!(stdout.contains("changed 0"), "{stdout}");
}

#[test]
fn serial_runs_the_play_batch_by_batch_and_failures_stop_the_rest() {
    let site = Site::new(
        "- hosts: all
  serial: 1
  tasks:
    - shell: echo {{ inventory_hostname }}-a >> {{ out }}/log
    - shell: echo {{ inventory_hostname }}-b >> {{ out }}/log
",
    );
    let (ok, stdout, stderr) = site.run();
    assert!(ok, "{stdout}{stderr}");
    let log = site.dir.path().join("out/log");
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        "one-a\none-b\ntwo-a\ntwo-b\n"
    );
    assert!(stdout.contains("batch 2 of 2: two"), "{stdout}");
    let failing = |keywords: &str| {
        std::fs::remove_dir_all(site.dir.path().join("out")).unwrap();
        std::fs::create_dir(site.dir.path().join("out")).unwrap();
        std::fs::write(
            site.dir.path().join("site.yml"),
            format!(
                "- hosts: all
{keywords}  tasks:
    - shell: test {{{{ inventory_hostname }}}} != one
    - command:
        argv: [touch, '{{{{ out }}}}/{{{{ inventory_hostname }}}}']
"
            ),
        )
        .unwrap();
        let (ok, stdout, stderr) = site.run();
        assert!(!ok, "{stdout}{stderr}");
        (site.made(), stdout)
    };
    let (made, stdout) = failing("  serial: 1\n");
    assert!(made.is_empty(), "{made:?}");
    assert!(
        stdout.contains("stopped after another host failed"),
        "{stdout}"
    );
    let (made, stdout) = failing("  any_errors_fatal: true\n");
    assert!(made.is_empty(), "{made:?}");
    assert!(
        stdout.contains("stopping: a host failed, so the other host does not go on"),
        "{stdout}"
    );
    let (made, _) = failing("");
    assert_eq!(made, ["two"]);
    for (rescue, expected) in [
        ("", Vec::<String>::new()),
        (
            "      rescue:\n        - command: 'true'\n",
            vec!["one".to_owned(), "two".to_owned()],
        ),
    ] {
        std::fs::remove_dir_all(site.dir.path().join("out")).unwrap();
        std::fs::create_dir(site.dir.path().join("out")).unwrap();
        std::fs::write(
            site.dir.path().join("site.yml"),
            format!(
                "- hosts: all
  tasks:
    - block:
        - shell: test {{{{ inventory_hostname }}}} != one
{rescue}      any_errors_fatal: true
    - command:
        argv: [touch, '{{{{ out }}}}/{{{{ inventory_hostname }}}}']
"
            ),
        )
        .unwrap();
        let (_, stdout, stderr) = site.run();
        assert_eq!(site.made(), expected, "{stdout}{stderr}");
    }
    std::fs::write(
        site.dir.path().join("site.yml"),
        "- hosts: all
  tasks:
    - shell: test {{ inventory_hostname }} != one
- hosts: all
  serial: 1
  tasks:
    - command:
        argv: [touch, '{{ out }}/later-{{ inventory_hostname }}']
",
    )
    .unwrap();
    let (ok, stdout, _) = site.run();
    assert!(!ok);
    assert!(!stdout.contains("batch "), "{stdout}");
    assert!(site.made().contains(&"later-two".to_owned()), "{stdout}");
    std::fs::write(
        site.dir.path().join("site.yml"),
        "- hosts: all\n  serial: 0%\n  tasks:\n    - command: echo\n",
    )
    .unwrap();
    let (ok, _, stderr) = site.run();
    assert!(
        !ok && stderr.contains("`serial` must be a number of hosts or a percentage"),
        "{stderr}"
    );
}

#[test]
fn limit_and_tags_choose_hosts_and_tasks() {
    let site = Site::new(
        "- hosts: all
  tags: base
  tasks:
    - command:
        argv: [touch, '{{ out }}/plain-{{ inventory_hostname }}']
    - block:
        - command:
            argv: [touch, '{{ out }}/web-{{ inventory_hostname }}']
      tags: web
    - command:
        argv: [touch, '{{ out }}/always-{{ inventory_hostname }}']
      tags: always
    - command:
        argv: [touch, '{{ out }}/debug-{{ inventory_hostname }}']
      tags: [never, debug]
",
    );
    let out = site.dir.path().join("out");
    let made = |flags: &[&str]| {
        std::fs::remove_dir_all(&out).unwrap();
        std::fs::create_dir(&out).unwrap();
        let (ok, stdout, stderr) = site.run_with(flags);
        assert!(ok, "{stdout}{stderr}");
        site.made()
    };
    assert_eq!(
        made(&["--limit", "one", "--tags", "web"]),
        ["always-one", "web-one"]
    );
    assert_eq!(
        made(&["--skip-tags", "web,always"]),
        ["plain-one", "plain-two"]
    );
    assert_eq!(
        made(&["-l", "two", "-t", "debug"]),
        ["always-two", "debug-two"]
    );
    assert_eq!(made(&["--tags", "base", "--limit", "one"]).len(), 4);
    assert_eq!(
        made(&[
            "--tags",
            "base",
            "--skip-tags",
            "debug",
            "--limit",
            "one:two"
        ])
        .len(),
        6
    );
    let (ok, stdout, stderr) = site.run_with(&["--tags", "webb"]);
    assert!(!ok);
    assert!(
        stderr.contains("no task has the tag `webb`\n  hint: did you mean `web`?"),
        "{stdout}{stderr}"
    );
    let (ok, stdout, stderr) = site.run_with(&["--limit", "three"]);
    assert!(!ok);
    assert!(
        stderr.contains("`three` in `--limit` matches no host or group"),
        "{stdout}{stderr}"
    );
    let (ok, stdout, stderr) = site.run_with(&["--limit", "!onee"]);
    assert!(!ok);
    assert!(
        stderr
            .contains("`onee` in `--limit` matches no host or group\n  hint: did you mean `one`?"),
        "{stdout}{stderr}"
    );
    let (ok, stdout, stderr) = site.run_with(&["--limit", "!o*"]);
    assert!(ok, "{stdout}{stderr}");
    assert!(
        stdout.contains("  two") && !stdout.contains("  one "),
        "{stdout}"
    );
}

#[test]
fn environment_reaches_commands_and_inner_values_win() {
    let site = Site::new(
        "- hosts: one
  environment:
    PLAY_LEVEL: play
    SHARED: play
  tasks:
    - block:
        - command:
            argv: [sh, -c, 'touch \"{{ out }}/$PLAY_LEVEL-$BLOCK_LEVEL-$SHARED-$TASK_LEVEL\"']
          environment:
            TASK_LEVEL: '{{ 40 + 2 }}'
            SHARED: task
      environment:
        BLOCK_LEVEL: block
",
    );
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert_eq!(site.made(), ["play-block-task-42"]);
    let wrong = Site::new(
        "- hosts: one\n  tasks:\n    - file:\n        path: /tmp\n        state: directory\n      environment:\n        A: b\n",
    )
    .run();
    assert!(
        wrong
            .2
            .contains("`environment` only applies to `command` and `shell`, not `file`"),
        "{}",
        wrong.2
    );
}

#[test]
fn delegation_is_checked_before_the_run() {
    let site = Site::new(
        "- hosts: one
  become: true
  tasks:
    - stat:
        path: /
      delegate_to: localhost
    - copy:
        content: x
        dest: /tmp/x
      delegate_to: localhost
      become: false
    - reboot: {}
      delegate_to: two
",
    );
    let (ok, _, err) = site.run();
    assert!(!ok);
    for expected in [
        "a task delegated to localhost runs as you, without `become`",
        "set `become: false` on the task",
        "`copy` cannot be delegated to localhost yet",
        "`reboot` cannot be delegated yet",
    ] {
        assert!(err.contains(expected), "missing {expected:?} in:\n{err}");
    }
}

#[test]
fn change_lines_are_hidden_when_arguments_hold_secrets() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - file:
        path: \"{{ out }}/plain{{ env('EMBER_TEST_UNSET_TOKEN', '') }}\"
        state: directory
",
    );
    let (ok, out, err) = site.run_with(&["--check", "--diff"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("details hidden because they contain secrets"),
        "{out}"
    );
    assert!(!out.contains("/plain"), "{out}");
}

#[test]
fn the_default_view_shows_changes_failures_and_where_values_come_from() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - command: 'true'
      changed_when: false
    - command: touch '{{ out }}/a'
    - debug:
        msg: hello
    - command: cat '{{ out }}/missing'
",
    );
    let (ok, out, _) = site.run_raw("site.yml", &[], None);
    assert!(!ok);
    let out: String = out
        .lines()
        .map(|line| {
            let mut words: Vec<&str> = line.split("  ").collect();
            if words.len() > 1
                && words.last().is_some_and(|last| {
                    last.strip_suffix(" s")
                        .is_some_and(|number| number.parse::<f64>().is_ok())
                })
            {
                words.pop();
            }
            words.join("  ") + "\n"
        })
        .collect();
    for expected in [
        "~ command  site.yml:5\n",
        "• debug  site.yml:6\n    hello\n",
        "✗ command  site.yml:8\n    failed with exit code 1\n    | cat: ",
        "╭─ site.yml:8\n    8 │     - command: cat '{{ out }}/missing'\n",
        "╰─ `out` is set in group_vars/all.yml:3",
        "✓ command  site.yml:3\n~ command  site.yml:5\n",
        "  one  ok 2  changed 1  skipped 0  failed 1",
    ] {
        assert!(out.contains(expected), "missing {expected:?} in:\n{out}");
    }
    assert!(!out.contains("task command"), "{out}");
}

#[test]
fn colours_mark_roles_change_kinds_diffs_and_failures() {
    let site = Site::new("- hosts: one\n  roles:\n    - app\n");
    let root = site.dir.path();
    std::fs::write(root.join("out/old"), "a\nb\n").unwrap();
    std::fs::write(root.join("out/gone"), "").unwrap();
    write(
        root,
        "roles/app/tasks/main.yml",
        "- copy:
    content: \"a\\nc\\n\"
    dest: '{{ out }}/old'
- file:
    path: '{{ out }}/gone'
    state: absent
- command: cat '{{ out }}/missing'
",
    );
    let (ok, out, _) = site.run_raw("site.yml", &["--diff", "--color", "always"], None);
    assert!(!ok);
    let dir = root.join("out");
    let dir = dir.display();
    for expected in [
        "\x1b[34mapp ›\x1b[0m copy".to_owned(),
        format!(
            "\x1b[33m~ replace\x1b[0m the content of \x1b[1m{dir}/old\x1b[0m \x1b[2m(4 bytes)\x1b[0m"
        ),
        format!("\x1b[31m- remove\x1b[0m file \x1b[1m{dir}/gone\x1b[0m"),
        "\x1b[31m-b\x1b[0m".to_owned(),
        "\x1b[32m+c\x1b[0m".to_owned(),
        "\x1b[1mcommand\x1b[0m".to_owned(),
        "\x1b[1;31mfailed with exit code 1\x1b[0m".to_owned(),
        "\x1b[36mout\x1b[0m \x1b[2mis set in\x1b[0m group_vars/all.yml:3".to_owned(),
        "\x1b[1mone\x1b[0m".to_owned(),
    ] {
        assert!(out.contains(&expected), "missing {expected:?} in:\n{out:?}");
    }
    let (_, verbose, _) = site.run_raw("site.yml", &["-v", "--color", "always"], None);
    for expected in [
        "\x1b[2mtask\x1b[0m \x1b[1mcopy\x1b[0m",
        "  one  \x1b[32mok\x1b[0m",
        "  one  \x1b[1;31mfailed",
    ] {
        assert!(
            verbose.contains(expected),
            "missing {expected:?} in:\n{verbose:?}"
        );
    }
    let (_, plain, _) = site.run_raw("site.yml", &["--color", "never"], None);
    assert!(!plain.contains('\x1b'), "{plain}");
    assert!(
        plain.contains("╰─ `out` is set in group_vars/all.yml:3"),
        "{plain}"
    );
}

#[test]
fn shell_runs_scripts_with_pipes_and_environment() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - shell: |
        printf 'b\\na\\n' | sort
        echo \"$GREETING\" > {{ out }}/greeting
      environment:
        GREETING: hello
      register: sorted
      changed_when: false
    - debug:
        msg: \"{{ sorted.stdout_lines | join(',') }}\"
",
    );
    let (ok, out, err) = site.run_raw("site.yml", &["-v"], None);
    assert!(ok, "{out}{err}");
    assert!(out.contains("  one  ok: a,b\n"), "{out}");
    assert_eq!(
        std::fs::read_to_string(site.dir.path().join("out/greeting")).unwrap(),
        "hello\n"
    );
    let (_, out, _) = site.run_raw("site.yml", &["--check", "-v"], None);
    assert!(
        untimed(&out).contains(
            "task shell  (site.yml:3:7)\n  one  skipped: commands do not run in check mode\n"
        ),
        "{out}"
    );
}

#[test]
fn tasks_reading_results_unknown_in_check_mode_are_unknown_too() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - command: echo '[1, 2]'
      register: listed
      changed_when: false
    - set_fact:
        served: \"{{ listed.stdout | from_json }}\"
      when: listed.stdout | trim | length > 0
    - set_fact:
        served: \"{{ served | default([]) }}\"
    - debug:
        msg: \"{{ served | length }}\"
",
    );
    let (ok, out, err) = site.run_raw("site.yml", &["--check", "-v"], None);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("  one  skipped: reads `listed`, which check mode could not know\n"),
        "{out}"
    );
    assert!(
        out.contains("  one  skipped: reads `served`, which check mode could not know\n"),
        "{out}"
    );
    let (ok, out, err) = site.run_raw("site.yml", &["-v"], None);
    assert!(ok, "{out}{err}");
    assert!(out.contains("  one  ok: 2\n"), "{out}");
}

#[test]
fn a_missing_parent_is_unknown_in_check_mode_only() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - copy:
        content: x
        dest: '{{ out }}/conf.d/ember.conf'
",
    );
    let (ok, out, err) = site.run_raw("site.yml", &["--check"], None);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("/out/conf.d does not exist yet; a package or command earlier in the run may create it\n"),
        "{out}"
    );
    assert!(
        out.contains("  one  ok 0  changed 0  skipped 0  failed 0  unknown 1\n"),
        "{out}"
    );
    let (ok, out, _) = site.run_raw("site.yml", &[], None);
    assert!(!ok);
    assert!(
        out.contains("/out/conf.d` is not a directory; create it first"),
        "{out}"
    );
}

#[test]
fn confirm_applies_only_after_yes() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - file:
        path: '{{ out }}/made'
        state: directory
",
    );
    let made = site.dir.path().join("out/made");
    let (ok, out, err) = site.run_raw("site.yml", &["--confirm"], Some("n\n"));
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("checking first: nothing is changed until you confirm"),
        "{out}"
    );
    assert!(out.contains("apply the changes to one? [y/N] n\n"), "{out}");
    assert!(out.contains("nothing was changed"), "{out}");
    assert!(!made.exists());
    let (ok, out, err) = site.run_raw("site.yml", &["--confirm"], Some("y\n"));
    assert!(ok, "{out}{err}");
    assert!(made.is_dir(), "{out}");
    assert!(
        out.ends_with("  one  ok 0  changed 1  skipped 0  failed 0\n"),
        "{out}"
    );
    let (ok, out, err) = site.run_raw("site.yml", &["--confirm"], None);
    assert!(ok, "{out}{err}");
    assert!(out.contains("nothing to change"), "{out}");
    assert!(!out.contains("[y/N]"), "{out}");
}

#[test]
fn needs_let_a_failed_host_run_only_the_plays_that_do_not_depend_on_it() {
    let site = Site::new(
        "- name: first
  hosts: all
  tasks:
    - command: 'false'
      when: inventory_hostname == 'one'
- name: second
  hosts: all
  needs: [first]
  tasks:
    - command: touch '{{ out }}/second-{{ inventory_hostname }}'
- name: after
  hosts: all
  tasks:
    - command: touch '{{ out }}/after-{{ inventory_hostname }}'
- name: always
  hosts: all
  needs: []
  tasks:
    - command: touch '{{ out }}/always-{{ inventory_hostname }}'
",
    );
    let made = |name: &str| site.dir.path().join("out").join(name).exists();
    let (ok, out, err) = site.run();
    assert!(!ok, "{out}{err}");
    assert!(
        out.contains(
            "play second\n  one  left out: it did not finish `first`, which this play needs\n"
        ),
        "{out}"
    );
    assert!(
        !out.contains("left out: it did not finish `second`"),
        "{out}"
    );
    assert!(err.contains("1 host did not finish"), "{err}");
    assert!(!made("second-one") && !made("after-one") && made("always-one"));
    assert!(made("second-two") && made("after-two") && made("always-two"));
}

#[test]
fn a_play_that_needs_nothing_runs_after_every_host_failed() {
    let site = Site::new(
        "- name: first
  hosts: all
  tasks:
    - command: 'false'
- name: second
  hosts: all
  tasks:
    - command: touch '{{ out }}/second-{{ inventory_hostname }}'
- name: last
  hosts: all
  needs: []
  tasks:
    - command: touch '{{ out }}/last-{{ inventory_hostname }}'
",
    );
    let made = |name: &str| site.dir.path().join("out").join(name).exists();
    let (ok, out, err) = site.run();
    assert!(!ok, "{out}{err}");
    assert!(!out.contains("play second"), "{out}");
    assert!(out.contains("play last"), "{out}");
    assert!(!made("second-one") && made("last-one") && made("last-two"));
}

#[test]
fn needs_are_checked_before_the_run() {
    let site = Site::new(
        "- name: a
  hosts: all
  tasks:
    - command: echo hi
      register: said
- name: b
  hosts: all
  needs: []
  tasks:
    - debug:
        msg: '{{ said.stdout }}'
- name: c
  hosts: all
  needs: [a, nope, d]
  tasks:
    - debug:
        msg: '{{ said.stdout }}'
- name: d
  hosts: all
  tasks:
    - debug:
        msg: '{{ said.stdout }}'
",
    );
    let (ok, out, err) = site.run();
    assert!(!ok, "{out}{err}");
    assert!(
        err.contains(
            "hint: `said` is set in play `a`, which this play does not need; add it to `needs`"
        ),
        "{err}"
    );
    assert!(
        err.contains("site.yml:11:14: a value is undefined"),
        "{err}"
    );
    assert!(
        err.contains("site.yml:14:14: `needs` names `nope`, and no play above has that name"),
        "{err}"
    );
    assert!(
        err.contains("site.yml:14:20: `needs` names `d`, which does not run before this play"),
        "{err}"
    );
    assert!(err.contains("3 problems found"), "{err}");
}

#[test]
fn timeout_stops_a_task_and_everything_it_started() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - command: sh -c 'sleep 300 & echo $! > {{ out }}/child; wait'
      timeout: 1
      ignore_errors: true
      register: slept
    - block:
        - command: sleep 300
          ignore_errors: true
          register: blocked
      timeout: 1
    - command: sleep 300
      delegate_to: localhost
      timeout: 1
      ignore_errors: true
      register: here
    - command: 'true'
      timeout: 5
    - assert:
        that:
          - slept is failed
          - blocked is failed
          - here is failed
",
    );
    let started = std::time::Instant::now();
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert!(started.elapsed().as_secs() < 30, "{out}");
    assert_eq!(
        out.matches("the task timed out after 1 s").count(),
        3,
        "{out}"
    );
    let child = std::fs::read_to_string(site.dir.path().join("out/child")).unwrap();
    assert!(
        !std::path::Path::new(&format!("/proc/{}", child.trim())).exists(),
        "the background sleep {child} still runs"
    );
}

#[test]
fn timeout_takes_whole_seconds() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - command: 'true'
      timeout: 0
    - command: 'true'
      timeout: '5'
",
    );
    let (ok, out, err) = site.run();
    assert!(!ok, "{out}{err}");
    assert!(
        err.contains("site.yml:4:16: `timeout` must be a number of seconds from 1 to 604800"),
        "{err}"
    );
    assert!(err.contains("site.yml:6:16: `timeout` must be"), "{err}");
}

#[test]
fn a_failure_names_built_in_values_as_built_in() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - command: test '{{ inventory_hostname }}' = nope
",
    );
    let (ok, out, err) = site.run();
    assert!(!ok, "{out}{err}");
    assert!(
        out.contains("╰─ `inventory_hostname` is built in\n"),
        "{out}"
    );
    assert!(!out.contains("built-in"), "{out}");
}

#[test]
fn start_at_task_leaves_out_the_tasks_before_it() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - name: first
      command: touch '{{ out }}/first'
- hosts: one
  tasks:
    - name: second
      command: touch '{{ out }}/second'
    - name: third
      command: touch '{{ out }}/third'
",
    );
    let out_dir = site.dir.path().join("out");
    let (ok, out, err) = site.run_with(&["--start-at-task", "second"]);
    assert!(ok, "{out}{err}");
    assert!(!out_dir.join("first").exists(), "{out}");
    assert!(out_dir.join("second").exists() && out_dir.join("third").exists());
    let (ok, out, err) = site.run_with(&["--start-at-task", "secnd"]);
    assert!(!ok, "{out}{err}");
    assert!(
        err.contains("`--start-at-task`: no task is named `secnd`\n  hint: did you mean `second`?"),
        "{err}"
    );
}

#[test]
fn step_asks_before_each_task() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - name: first
      command: touch '{{ out }}/first'
    - name: second
      command: touch '{{ out }}/second'
    - name: third
      command: touch '{{ out }}/third'
    - name: fourth
      command: touch '{{ out }}/fourth'
",
    );
    let made = |name: &str| site.dir.path().join("out").join(name).exists();
    let (ok, out, err) = site.run_raw("site.yml", &["--step"], Some("n\ny\nc\n"));
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("run first? [y]es, [n]o, [c]ontinue without asking n\n"),
        "{out}"
    );
    assert!(!out.contains("run fourth?"), "{out}");
    assert!(!made("first") && made("second") && made("third") && made("fourth"));
}

#[test]
fn check_mode_can_be_set_per_task_and_read() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - command: touch '{{ out }}/real-{{ check_mode }}'
      check_mode: false
    - command: touch '{{ out }}/normal-{{ check_mode }}'
    - block:
        - command: touch '{{ out }}/pretend-{{ check_mode }}'
      check_mode: true
",
    );
    let (ok, out, err) = site.run_with(&["--check"]);
    assert!(ok, "{out}{err}");
    assert_eq!(site.made(), ["real-True"]);
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert_eq!(site.made(), ["normal-False", "real-False", "real-True"]);
    let message =
        Site::new("- hosts: one\n  tasks:\n    - command: echo '{{ ansible_check_mode }}'\n").run();
    assert!(message.2.contains("use `check_mode`"), "{}", message.2);
}

#[test]
fn a_failure_inside_rescue_is_not_reported_by_check() {
    let site = Site::new(
        "- hosts: all
  tasks:
    - block:
        - command: 'true'
      rescue:
        - fail:
            msg: the release did not start
      always:
        - debug:
            msg: done
",
    );
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
}

#[test]
fn rescue_and_always_catch_failures_per_host() {
    let site = Site::new(
        "- hosts: all
  tasks:
    - block:
        - block:
            - command: 'false'
              when: inventory_hostname == 'one'
            - command: touch '{{ out }}/inner-{{ inventory_hostname }}'
          always:
            - command: touch '{{ out }}/inner-always-{{ inventory_hostname }}'
        - command: touch '{{ out }}/body-{{ inventory_hostname }}'
      rescue:
        - command: touch '{{ out }}/rescue-{{ inventory_hostname }}'
      always:
        - command: touch '{{ out }}/always-{{ inventory_hostname }}'
    - command: touch '{{ out }}/after-{{ inventory_hostname }}'
    - block:
        - command: 'false'
          when: inventory_hostname == 'two'
      always:
        - command: touch '{{ out }}/last-always-{{ inventory_hostname }}'
    - command: touch '{{ out }}/end-{{ inventory_hostname }}'
",
    );
    let (ok, out, err) = site.run_with(&[]);
    assert!(!ok, "{out}{err}");
    assert_eq!(
        site.made(),
        [
            "after-one",
            "after-two",
            "always-one",
            "always-two",
            "body-two",
            "end-one",
            "inner-always-one",
            "inner-always-two",
            "inner-two",
            "last-always-one",
            "last-always-two",
            "rescue-one",
        ]
    );
    assert!(
        out.contains("  one  ok 0  changed 6  skipped 1  failed 0  rescued 1"),
        "{out}"
    );
    assert!(
        out.contains("  two  ok 0  changed 6  skipped 1  failed 1"),
        "{out}"
    );
}

#[test]
fn run_executes_every_task_on_every_host() {
    let site = Site::new(
        "- name: Local
  hosts: all
  tasks:
    - name: Greet {{ inventory_hostname }}
      command: echo hello
    - command:
        cmd: touch never
        creates: /
    - command:
        argv: [touch, '{{ out }}/{{ inventory_hostname }}']
",
    );
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert!(out.contains("connected to 2 of 2 hosts"), "{out}");
    assert!(
        out.contains("play Local\ntask Greet {{ inventory_hostname }}"),
        "{out}"
    );
    assert!(out.contains("  one  skipped: / exists"), "{out}");
    assert!(
        out.contains("  one  ok 0  changed 2  skipped 1  failed 0"),
        "{out}"
    );
    assert!(
        out.contains("  two  ok 0  changed 2  skipped 1  failed 0"),
        "{out}"
    );
    assert_eq!(site.made(), ["one", "two"]);
}

#[test]
fn a_failed_host_stops_while_the_others_go_on() {
    let site = Site::new(
        "- name: Local
  hosts: all
  tasks:
    - name: Only one passes
      command: sh -c 'echo \"no {{ inventory_hostname }}\" >&2; test {{ inventory_hostname }} = one'
    - command:
        argv: [touch, '{{ out }}/{{ inventory_hostname }}']
",
    );
    let (ok, out, err) = site.run();
    assert!(!ok);
    assert!(out.contains("task Only one passes"), "{out}");
    assert!(
        out.contains("  two  failed with exit code 1\n    | no two\n"),
        "{out}"
    );
    assert!(
        out.contains("  two  ok 0  changed 0  skipped 0  failed 1"),
        "{out}"
    );
    assert!(err.contains("error: 1 host did not finish"), "{err}");
    assert_eq!(site.made(), ["one"]);
}

#[test]
fn secret_tasks_hide_their_output() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - command: sh -c 'echo topsecret >&2; exit 3'
      secret: true
",
    );
    let (ok, out, _) = site.run();
    assert!(!ok);
    assert!(out.contains("failed with exit code 3"), "{out}");
    assert!(
        out.contains("output hidden because the task is secret"),
        "{out}"
    );
    assert!(!out.contains("topsecret"), "{out}");
}

#[test]
fn nothing_runs_when_the_plan_has_problems() {
    let site = Site::new(
        "- hosts: all
  tasks:
    - command:
        argv: [touch, '{{ out }}/{{ inventory_hostname }}']
    - command: echo {{ missing }}
",
    );
    let (ok, out, err) = site.run();
    assert!(!ok);
    assert!(err.contains("1 problem found; nothing was run"), "{err}");
    assert!(!out.contains("connected"), "{out}");
    assert!(site.made().is_empty());
}

#[test]
fn unreachable_hosts_are_reported_while_the_others_run() {
    let site = Site::new(
        "- hosts: all
  tasks:
    - command:
        argv: [touch, '{{ out }}/{{ inventory_hostname }}']
",
    );
    std::fs::create_dir(site.dir.path().join("host_vars")).unwrap();
    std::fs::write(
        site.dir.path().join("host_vars/two.yml"),
        "connection:\n  type: ssh\n  host: 127.0.0.1\n  port: 1\n  ssh_options: [-F, /dev/null, -o, BatchMode=yes]\n",
    )
    .unwrap();
    let (ok, out, err) = site.run();
    assert!(!ok);
    assert!(out.contains("unreachable: two: "), "{out}");
    assert!(out.contains("connected to 1 of 2 hosts"), "{out}");
    assert!(out.contains("  two  unreachable"), "{out}");
    assert!(err.contains("1 host did not finish"), "{err}");
    assert_eq!(site.made(), ["one"]);
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn run_works_over_ssh_in_the_lab() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let agent = root.join("target/x86_64-unknown-linux-musl/debug/ember-agent");
    assert!(
        agent.is_file(),
        "build it first: cargo build -p ember-agent --target x86_64-unknown-linux-musl"
    );
    let agents = tempfile::tempdir().unwrap();
    std::fs::copy(&agent, agents.path().join("ember-agent-x86_64")).unwrap();
    let site = tempfile::tempdir().unwrap();
    std::fs::create_dir(site.path().join("host_vars")).unwrap();
    std::fs::write(site.path().join("hosts.yml"), "all:\n  hosts:\n    lab:\n").unwrap();
    std::fs::write(
        site.path().join("ember.yml"),
        "id: 00000000-0000-4000-8000-1ab000000000\n",
    )
    .unwrap();
    let config = root.join("lab/.state/ssh_config").canonicalize().unwrap();
    std::fs::write(
        site.path().join("host_vars/lab.yml"),
        format!(
            "connection:\n  host: ember-target\n  ssh_options: [-F, '{}']\n",
            config.display()
        ),
    )
    .unwrap();
    std::fs::write(
        site.path().join("site.yml"),
        "- hosts: lab
  tasks:
    - file:
        path: /tmp/ember-run
        state: absent
    - file:
        path: /tmp/ember-run/releases/r1
        state: directory
        mode: '0750'
        owner: ops
    - file:
        path: /tmp/ember-run/current
        state: link
        src: releases/r1
    - copy:
        content: '{{ \"line\\n\" * 20000 }}'
        dest: /tmp/ember-run/current/big
        mode: '0600'
      notify: big changed
    - command:
        cmd: id -un
        stdin: ignored
    - command:
        argv: [test, '{{ facts.user.name }}-{{ facts.os.family }}', '=', ops-debian]
  handlers:
    - name: big changed
      command: test -s /tmp/ember-run/current/big
",
    )
    .unwrap();
    let run = |flags: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_ember"))
            .arg("-i")
            .arg(site.path().join("hosts.yml"))
            .arg("run")
            .arg("-v")
            .arg(site.path().join("site.yml"))
            .args(flags)
            .env("EMBER_AGENT_DIR", agents.path())
            .output()
            .unwrap();
        let out = String::from_utf8(output.stdout).unwrap();
        assert!(
            output.status.success(),
            "{out}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        out
    };
    let first = run(&[]);
    assert!(first.contains("connected to 1 of 1 hosts"), "{first}");
    let checked = run(&["--check", "--diff"]);
    assert!(
        checked.contains("  lab  ok 0  changed 4  skipped 0  failed 0  unknown 3"),
        "{checked}"
    );
    assert!(
        checked.contains("    + create directory /tmp/ember-run/releases/r1 (mode 0750)\n"),
        "{checked}"
    );
    assert!(!checked.contains("owner ops"), "{checked}");
    let again = run(&[]);
    assert!(
        again.contains("  lab  ok 0  changed 7  skipped 0  failed 0"),
        "{again}"
    );
}

#[test]
fn files_are_checked_then_changed_once() {
    let site = Site::new(
        "- hosts: one
  vars:
    app: '{{ out }}/app'
  tasks:
    - file:
        path: '{{ app }}/releases/r1'
        state: directory
        mode: '0750'
    - file:
        path: '{{ app }}/current'
        state: link
        src: releases/r1
    - command: echo deployed
",
    );
    let (ok, out, err) = site.run_with(&["--check", "--diff"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.starts_with("check mode: hosts are read, nothing is changed"),
        "{out}"
    );
    assert!(out.contains("    + create directory "), "{out}");
    assert!(out.contains("/app/releases/r1 (mode 0750)\n"), "{out}");
    assert!(
        out.contains("  one  skipped: commands do not run in check mode"),
        "{out}"
    );
    assert!(out.contains("(check mode)"), "{out}");
    assert!(site.made().is_empty());

    let (ok, out, err) = site.run_with(&["--diff"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("/app/current -> releases/r1"), "{out}");
    assert!(
        out.contains("  one  ok 0  changed 3  skipped 0  failed 0"),
        "{out}"
    );
    let current = site.dir.path().join("out/app/current");
    assert_eq!(
        std::fs::read_link(current).unwrap(),
        PathBuf::from("releases/r1")
    );

    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("  one  ok 2  changed 1  skipped 0  failed 0"),
        "{out}"
    );
    assert!(!out.contains("~"), "{out}");
}

#[test]
fn check_follows_registered_results_and_loop_items() {
    let site = Site::new(
        "- hosts: all
  vars:
    users:
      - {name: ana, shell: /bin/sh}
      - {name: bo, shell: /bin/zsh}
  tasks:
    - command: id -u
      register: uid
      changed_when: false
    - command: echo {{ uid.stdout_lines | first }} {{ uid.stdotu }}
    - command: echo {{ item.nmae }}
      loop: '{{ users }}'
    - command: echo {{ only_on_one }}
      when: inventory_hostname == 'one'
    - command: echo {{ row.name }} {{ i }}
      loop: '{{ uid.stdout_lines }}'
      loop_control:
        loop_var: row
        index_var: i
      register: rows
    - command: echo {{ rows.results[0].row }} {{ rows.results[0].rc }} {{ rows.resluts }}
    - command: 'true'
      register: inventory_hostname
    - command: 'true'
      loop: '{{ users[0] }}'
    - command: 'true'
      changed_when: done.rc == 0
",
    );
    std::fs::create_dir(site.dir.path().join("host_vars")).unwrap();
    std::fs::write(
        site.dir.path().join("host_vars/one.yml"),
        "only_on_one: hi\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ember"))
        .arg("-i")
        .arg(site.dir.path().join("hosts.yml"))
        .arg("check")
        .arg(site.dir.path().join("site.yml"))
        .output()
        .unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    let expected = [
        "site.yml:10:16: a value is undefined",
        "`uid` has no `stdotu`; it has changed, failed, skipped",
        "site.yml:11:16: a value is undefined: `item.nmae` is undefined",
        "site.yml:21:16: a value is undefined: `rows.resluts`",
        "`rows` has no `resluts`; it has changed, failed, skipped, msg, results",
        "site.yml:23:17: `inventory_hostname` cannot be registered",
        "site.yml:25:13: `loop` must be a list",
        "site.yml:27:21: a value is undefined",
        "not defined: `done`",
        "6 problems found; nothing was run",
    ];
    let mut at = 0;
    for text in expected {
        let found = err[at..].find(text);
        assert!(found.is_some(), "missing {text:?} in order in:\n{err}");
        at += found.unwrap_or(0);
    }
    assert!(!err.contains("only_on_one"), "{err}");
    assert!(!err.contains("site.yml:16"), "{err}");
}

#[test]
fn run_uses_when_loop_and_registered_results() {
    let site = Site::new(
        "- hosts: all
  tasks:
    - command: echo '{{ inventory_hostname }} {{ \"{{ not_a_template }}\" }}'
      register: greeting
      changed_when: false
    - command:
        argv: [touch, '{{ out }}/{{ greeting.stdout_lines[0].split()[1] | length }}-{{ inventory_hostname }}']
      when: greeting.stdout is search('not_a_template')
    - command:
        argv: [touch, '{{ out }}/{{ item.name }}-{{ i }}-{{ inventory_hostname }}']
      loop:
        - {name: a, wanted: true}
        - {name: b, wanted: false}
        - {name: c, wanted: true}
      loop_control:
        index_var: i
        label: '{{ item.name }}'
      when: item.wanted
      register: touched
    - command: echo {{ touched.results | selectattr('changed') | length }}
      register: count
      changed_when: false
      failed_when: count.stdout != '2'
    - assert:
        that: touched.results | map(attribute='i') | list == [0, 1, 2]
    - command: 'false'
      when: inventory_hostname == 'two'
      ignore_errors: true
    - command:
        argv: [touch, '{{ out }}/end-{{ inventory_hostname }}']
",
    );
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("  one  ok\n    | 2\n  two  ok\n    | 2\n"),
        "{out}"
    );
    assert!(
        out.contains(
            "  one  changed  (a)\n  one  skipped: `item.wanted` is false  (b)\n  one  changed  (c)"
        ),
        "{out}"
    );
    assert!(out.contains("  one  skipped: `inventory_hostname == 'two'` is false\n  two  failed (ignored) with exit code 1"), "{out}");
    assert!(
        out.contains("  one  ok 3  changed 3  skipped 1  failed 0\n"),
        "{out}"
    );
    assert!(
        out.contains("  two  ok 3  changed 3  skipped 0  failed 0  ignored 1\n"),
        "{out}"
    );
    assert_eq!(
        site.made(),
        [
            "2-one", "2-two", "a-0-one", "a-0-two", "c-2-one", "c-2-two", "end-one", "end-two"
        ]
    );
}

#[test]
fn failed_when_and_loop_failures_stop_the_host() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - command: sh -c 'echo broken; exit 0'
      register: probe
      failed_when: \"'broken' in probe.stdout\"
    - command: 'true'
",
    );
    let (ok, out, _) = site.run();
    assert!(!ok);
    assert!(
        out.contains("  one  failed with exit code 0\n    | broken"),
        "{out}"
    );
    assert!(
        out.contains("  one  ok 0  changed 0  skipped 0  failed 1"),
        "{out}"
    );
    let site = Site::new(
        "- hosts: one
  tasks:
    - command: test {{ item }} -lt 2
      loop: [1, 2, 3]
    - command: 'true'
",
    );
    let (ok, out, _) = site.run();
    assert!(!ok);
    assert!(out.contains("  one  changed  (1)\n  one  failed with exit code 1  (2)\n  one  failed with exit code 1  (3)"), "{out}");
}

fn write(root: &std::path::Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn motd_site() -> Site {
    let site = Site::new(
        "- hosts: one
  roles:
    - motd
",
    );
    let root = site.dir.path();
    write(
        root,
        "roles/motd/defaults/main.yml",
        &format!(
            "motd_lines: [welcome, be nice]\nmotd_token: {}",
            site.encrypted("s3cret")
        ),
    );
    write(
        root,
        "roles/motd/templates/motd.j2",
        "# {{ managed }}\n{% for line in motd_lines %}\n{{ line }} on {{ inventory_hostname }}\n{% endfor %}\n",
    );
    write(root, "roles/motd/files/static.conf", "static = true\n");
    write(
        root,
        "roles/motd/tasks/main.yml",
        "- template:
    src: motd.j2
    dest: '{{ out }}/motd'
    mode: '0640'
- copy:
    src: static.conf
    dest: '{{ out }}/static.conf'
- copy:
    content: 'token={{ motd_token }}'
    dest: '{{ out }}/token'
    mode: '0600'
- copy:
    content: '{{ \"x\" * 40000 }}'
    dest: '{{ out }}/big'
",
    );
    site
}

#[test]
fn templates_and_files_are_written_once() {
    let site = motd_site();
    let (ok, out, err) = site.run_with(&["--check", "--diff"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("    +welcome on one\n    +be nice on one\n"),
        "{out}"
    );
    assert!(
        out.contains("    content hidden because it contains secrets"),
        "{out}"
    );
    assert!(!out.contains("s3cret"), "{out}");
    assert!(site.made().is_empty());

    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("  one  ok 0  changed 4  skipped 0  failed 0"),
        "{out}"
    );
    let motd = std::fs::read_to_string(site.dir.path().join("out/motd")).unwrap();
    assert_eq!(
        motd,
        "# Managed by Ember: local changes will be overwritten\nwelcome on one\nbe nice on one\n"
    );
    assert_eq!(
        std::fs::read_to_string(site.dir.path().join("out/token")).unwrap(),
        "token=s3cret"
    );
    assert_eq!(
        std::fs::metadata(site.dir.path().join("out/big"))
            .unwrap()
            .len(),
        40000
    );

    let (ok, out, err) = site.run_with(&["--diff"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("  one  ok 4  changed 0  skipped 0  failed 0"),
        "{out}"
    );

    std::fs::write(site.dir.path().join("out/motd"), "# edited by hand\n").unwrap();
    let (ok, out, err) = site.run_with(&["--diff"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("    -# edited by hand\n    +# Managed by Ember"),
        "{out}"
    );
    assert!(
        out.contains("  one  ok 3  changed 1  skipped 0  failed 0"),
        "{out}"
    );
}

#[test]
fn check_finds_missing_sources_and_template_mistakes() {
    let site = motd_site();
    let root = site.dir.path();
    write(
        root,
        "roles/motd/templates/motd.j2",
        "line one\n{{ motd_line }}\n",
    );
    write(
        root,
        "roles/motd/tasks/main.yml",
        "- template:
    src: motd.j2
    dest: /tmp/motd
- copy:
    src: missing.conf
    dest: /tmp/missing.conf
",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_ember"))
        .arg("-i")
        .arg(root.join("hosts.yml"))
        .arg("check")
        .arg(root.join("site.yml"))
        .output()
        .unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    assert!(
        err.contains("roles/motd/templates/motd.j2:2:1: a value is undefined"),
        "{err}"
    );
    assert!(err.contains("not defined: `motd_line`"), "{err}");
    assert!(err.contains("cannot find `missing.conf`; looked for roles/motd/files/missing.conf, roles/motd/missing.conf"), "{err}");
    assert!(err.contains("2 problems found"), "{err}");
}

fn web_site(tasks: &str) -> Site {
    let site = Site::new(
        "- hosts: one
  roles:
    - web
    - app
",
    );
    let root = site.dir.path();
    write(root, "roles/web/tasks/main.yml", tasks);
    write(
        root,
        "roles/web/handlers/main.yml",
        "- name: restart
  command:
    argv: [touch, '{{ out }}/web-restarted']
  notify: report
- name: report
  command: 'true'
- name: reload
  listen: config changed
  command:
    argv: [touch, '{{ out }}/web-reloaded']
",
    );
    write(
        root,
        "roles/app/tasks/main.yml",
        "- command: 'true'\n  changed_when: false\n",
    );
    write(
        root,
        "roles/app/handlers/main.yml",
        "- name: restart
  command:
    argv: [touch, '{{ out }}/app-restarted']
",
    );
    site
}

#[test]
fn handlers_run_once_at_the_end_and_only_when_notified() {
    let site = web_site(
        "- copy:
    content: one
    dest: '{{ out }}/config'
  notify: [restart, config changed]
- copy:
    content: two
    dest: '{{ out }}/other'
  notify: [restart, app.restart]
- command: 'true'
  changed_when: false
  notify: restart
",
    );
    let (ok, out, err) = site.run_with(&["--check"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("handler web.restart"), "{out}");
    assert!(site.made().is_empty());
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    let order: Vec<&str> = out
        .lines()
        .filter(|line| line.starts_with("handler "))
        .map(|line| line.split("  ").next().unwrap_or_default())
        .collect();
    assert_eq!(
        order,
        [
            "handler web.restart",
            "handler web.report",
            "handler web.reload",
            "handler app.restart"
        ]
    );
    assert_eq!(
        site.made(),
        [
            "app-restarted",
            "config",
            "other",
            "web-reloaded",
            "web-restarted"
        ]
    );
    for marker in ["app-restarted", "web-reloaded", "web-restarted"] {
        std::fs::remove_file(site.dir.path().join("out").join(marker)).unwrap();
    }
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert!(!out.contains("handler "), "{out}");
    assert_eq!(site.made(), ["config", "other"]);
}

#[test]
fn notified_handlers_survive_a_failed_run() {
    let site = web_site(
        "- copy:
    content: new
    dest: '{{ out }}/config'
  notify: restart
- command: test -e '{{ out }}/fixed'
- meta: flush_handlers
- command: 'true'
",
    );
    let (ok, out, _) = site.run();
    assert!(!ok);
    assert!(!out.contains("handler "), "{out}");
    assert_eq!(site.made(), ["config"]);
    std::fs::write(site.dir.path().join("out/fixed"), "").unwrap();
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert!(
        untimed(&out).contains("task copy  (roles/web/tasks/main.yml:1:3)\n  one  ok\n"),
        "{out}"
    );
    assert!(out.contains("  one  changed\nhandler web.restart"), "{out}");
    assert!(site.made().contains(&"web-restarted".to_owned()));
    std::fs::remove_file(site.dir.path().join("out/web-restarted")).unwrap();
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert!(!out.contains("handler "), "{out}");
}

#[test]
fn check_resolves_every_notify() {
    let site = web_site(
        "- command: 'true'
  notify: handler.web.restart
- command: 'true'
  notify: restat
- command: 'true'
  notify: '{{ which }}'
- command: 'true'
  notify: other.restart
- meta: end_batch
",
    );
    write(
        site.dir.path(),
        "site.yml",
        "- hosts: one
  roles: [web, app]
  handlers:
    - name: unused
      command: 'true'
",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_ember"))
        .arg("-i")
        .arg(site.dir.path().join("hosts.yml"))
        .arg("check")
        .arg(site.dir.path().join("site.yml"))
        .output()
        .unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    let expected = [
        "roles/web/tasks/main.yml:2:11: no handler answers to `handler.web.restart`",
        "did you mean `restart` or `app.restart`?",
        "roles/web/tasks/main.yml:4:11: no handler answers to `restat`",
        "handlers are named within their role",
        "roles/web/tasks/main.yml:6:11: handler names cannot be templated",
        "roles/web/tasks/main.yml:8:11: no handler answers to `other.restart`",
        "did you mean `restart` or `app.restart`?",
        "roles/web/tasks/main.yml:9:9: `meta: end_batch` is not supported yet",
        "site.yml:4:7: handler `unused` is never notified",
        "6 problems found",
    ];
    let mut at = 0;
    for text in expected {
        let found = err[at..].find(text);
        assert!(found.is_some(), "missing {text:?} in order in:\n{err}");
        at += found.unwrap_or(0);
    }
}

const FAILING: &str = "- copy:
    content: new
    dest: '{{ out }}/config'
  notify: restart
- command: test -e '{{ out }}/fixed'
";

fn since(out: &str) -> Vec<&str> {
    out.lines()
        .filter(|line| line.contains(" since "))
        .map(|line| line.split(": ").nth(1).unwrap_or_default())
        .collect()
}

#[test]
fn pending_handlers_belong_to_their_project() {
    let first = web_site(FAILING);
    let mut second = web_site(FAILING);
    second.state = first.state.clone();
    assert!(!first.run().0);
    std::fs::write(second.dir.path().join("out/fixed"), "").unwrap();
    std::fs::write(second.dir.path().join("out/config"), "new").unwrap();
    let (ok, out, err) = second.run();
    assert!(ok, "{out}{err}");
    assert!(!out.contains("handler "), "{out}");
    std::fs::write(first.dir.path().join("out/fixed"), "").unwrap();
    let (ok, out, err) = first.run();
    assert!(ok, "{out}{err}");
    assert_eq!(since(&out), ["handler web.restart"]);
    assert!(out.contains("handler web.restart  ("), "{out}");
}

#[test]
fn pending_handlers_that_no_longer_exist_are_reported_and_forgotten() {
    let site = web_site(FAILING);
    assert!(!site.run().0);
    let root = site.dir.path();
    write(
        root,
        "other.yml",
        "- hosts: one\n  tasks:\n    - command: 'true'\n",
    );
    let (ok, out, err) = site.run_playbook("other.yml", &[]);
    assert!(ok, "{out}{err}");
    assert_eq!(
        since(&out),
        ["handler web.restart, which this run does not include; it stays pending"]
    );
    let handlers = std::fs::read_to_string(root.join("roles/web/handlers/main.yml")).unwrap();
    write(
        root,
        "roles/web/handlers/main.yml",
        &handlers.replacen("- name: restart", "- name: restart now", 1),
    );
    write(
        root,
        "roles/web/tasks/main.yml",
        &FAILING.replace("notify: restart", "notify: restart now"),
    );
    std::fs::write(root.join("out/fixed"), "").unwrap();
    let (ok, out, err) = site.run_with(&["--check"]);
    assert!(ok, "{out}{err}");
    assert_eq!(
        since(&out),
        ["handler web.restart, which no longer exists; it would be forgotten"]
    );
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert_eq!(
        since(&out),
        ["handler web.restart, which no longer exists; forgotten"]
    );
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert!(since(&out).is_empty(), "{out}");
}

#[test]
fn a_project_needs_ember_yml_and_init_writes_it() {
    let site = Site::new("- hosts: one\n  tasks:\n    - command: 'true'\n");
    let root = site.dir.path();
    std::fs::remove_file(root.join("ember.yml")).unwrap();
    let ember = || Command::new(env!("CARGO_BIN_EXE_ember"));
    let check = || {
        ember()
            .arg("-i")
            .arg(root.join("hosts.yml"))
            .arg("check")
            .arg(root.join("site.yml"))
            .output()
            .unwrap()
    };
    let output = check();
    let err = String::from_utf8(output.stderr).unwrap();
    assert!(!output.status.success());
    assert!(err.contains("no ember.yml in `"), "{err}");
    assert!(
        err.contains("hint: run `ember init` in the project's root directory"),
        "{err}"
    );
    let output = ember().arg("init").arg(root).output().unwrap();
    assert!(output.status.success());
    let text = std::fs::read_to_string(root.join("ember.yml")).unwrap();
    assert!(text.starts_with("id: ") && text.len() == 41, "{text}");
    let output = ember().arg("init").arg(root).output().unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("already exists")
    );
    assert_eq!(
        std::fs::read_to_string(root.join("ember.yml")).unwrap(),
        text
    );
    assert!(check().status.success());
    std::fs::write(root.join("ember.yml"), "id: ops\nname: x\n").unwrap();
    let err = String::from_utf8(check().stderr).unwrap();
    assert!(err.contains("ember.yml:1:5: `id` must be a UUID"), "{err}");
    std::fs::create_dir(root.join("plays")).unwrap();
    std::fs::write(root.join("ember.yml"), text).unwrap();
    std::fs::rename(root.join("site.yml"), root.join("plays/site.yml")).unwrap();
    let output = ember()
        .arg("-i")
        .arg(root.join("hosts.yml"))
        .arg("check")
        .arg(root.join("plays/site.yml"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn set_fact_values_last_for_the_run() {
    let site = Site::new(
        "- hosts: all
  tasks:
    - set_fact:
        greeting: hello {{ inventory_hostname }}
        numbers: '{{ [1, 2] }}'
    - set_fact:
        total: '{{ (total | default(0)) + item }}'
      loop: '{{ numbers }}'
    - command:
        argv: [touch, '{{ out }}/{{ greeting | replace(\" \", \"-\") }}-{{ total }}']
    - command: echo seven
      register: said
      changed_when: false
    - set_fact:
        word: '{{ said.stdout }}'
- hosts: one
  tasks:
    - command:
        argv: [touch, '{{ out }}/{{ word }}']
",
    );
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert!(out.contains("task set_fact  ("), "{out}");
    assert!(out.contains("  one  ok 4  changed 2"), "{out}");
    assert_eq!(site.made(), ["hello-one-3", "hello-two-3", "seven"]);
}

#[test]
fn check_follows_set_fact() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - set_fact:
        cacheable: true
        inventory_hostname: x
        1bad: x
    - set_fact: [a]
    - set_fact:
        home: \"{{ env('HOME') }}\"
        static: [a, b]
    - command: echo {{ home }}
    - command: echo {{ static | join(',') }} {{ statik }}
",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_ember"))
        .arg("-i")
        .arg(site.dir.path().join("hosts.yml"))
        .arg("check")
        .arg(site.dir.path().join("site.yml"))
        .output()
        .unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    let expected = [
        "site.yml:4:20: `cacheable` is not supported",
        "site.yml:5:29: `inventory_hostname` is set by Ember and cannot be set",
        "site.yml:6:15: `1bad` is not a variable name",
        "site.yml:7:17: `set_fact` takes a map of variable names and values",
        "site.yml:11:16: `cmd` contains a secret",
        "site.yml:12:16: a value is undefined: `statik` is undefined",
        "6 problems found",
    ];
    let mut at = 0;
    for text in expected {
        let found = err[at..].find(text);
        assert!(found.is_some(), "missing {text:?} in order in:\n{err}");
        at += found.unwrap_or(0);
    }
}

#[test]
fn facts_are_gathered_once_by_the_plays_that_use_them() {
    let site = Site::new(
        "- hosts: all
  tasks:
    - command: 'true'
- hosts: one
  tasks:
    - command:
        argv: [touch, '{{ out }}/{{ facts.architecture }}-{{ facts.user.uid }}']
- hosts: all
  tasks:
    - command:
        argv: [touch, '{{ out }}/{{ inventory_hostname }}-{{ facts.cpu.count > 0 }}']
",
    );
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    let gathered: Vec<&str> = out
        .lines()
        .filter(|line| line.starts_with("facts from"))
        .map(|line| line.split(" in ").next().unwrap_or_default())
        .collect();
    assert_eq!(
        gathered,
        ["facts from 1 host", "facts from 1 host"],
        "{out}"
    );
    assert!(out.find("facts from").unwrap() > out.find("play one").unwrap());
    let uid = std::fs::metadata("/proc/self").map(|meta| {
        use std::os::unix::fs::MetadataExt;
        meta.uid()
    });
    assert_eq!(
        site.made(),
        [
            "one-True".to_owned(),
            "two-True".to_owned(),
            format!("{}-{}", std::env::consts::ARCH, uid.unwrap()),
        ]
    );
}

#[test]
fn check_knows_every_fact() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - command: echo {{ facts.os.codenam }}
    - command: echo {{ ansible_os_family }}
    - command: 'true'
      register: facts
    - set_fact:
        facts: x
",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_ember"))
        .arg("-i")
        .arg(site.dir.path().join("hosts.yml"))
        .arg("check")
        .arg(site.dir.path().join("site.yml"))
        .output()
        .unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    let expected = [
        "site.yml:3:16: a value is undefined",
        "`facts.os` has no `codenam`; it has id, name, family, version, major, codename, kernel",
        "site.yml:4:16: a value is undefined",
        "facts are under `facts`: use `facts.os.family`",
        "site.yml:6:17: `facts` cannot be registered: the name is taken",
        "site.yml:8:16: `facts` is set by Ember and cannot be set",
    ];
    let mut at = 0;
    for text in expected {
        let found = err[at..].find(text);
        assert!(found.is_some(), "missing {text:?} in order in:\n{err}");
        at += found.unwrap_or(0);
    }
}

#[test]
fn hostvars_reads_the_inventory_of_other_hosts() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - command:
        argv: [touch, \"{{ out }}/{{ hostvars['two'].ip }}-{{ hostvars.two.inventory_hostname_short }}\"]
    - copy:
        content: |
          {% for host in groups['all'] %}
          {{ host }}={{ hostvars[host].ip | default('none') }}
          {% endfor %}
        dest: '{{ out }}/hosts'
",
    );
    write(
        site.dir.path(),
        "host_vars/two.yml",
        "ip: 10.0.0.{{ number }}\nnumber: 2\n",
    );
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert_eq!(site.made(), ["10.0.0.2-two", "hosts"]);
    assert_eq!(
        std::fs::read_to_string(site.dir.path().join("out/hosts")).unwrap(),
        "one=none\ntwo=10.0.0.2\n"
    );
}

#[test]
fn check_reports_missing_hostvars_and_keeps_secrets() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - command: echo {{ hostvars['three'].ip }}
    - command: echo {{ hostvars['two'].ipp }}
    - command: echo {{ hostvars['two'].token }}
",
    );
    write(
        site.dir.path(),
        "host_vars/two.yml",
        "ip: 10.0.0.2\ntoken: \"{{ env('HOME') }}\"\n",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_ember"))
        .arg("-i")
        .arg(site.dir.path().join("hosts.yml"))
        .arg("check")
        .arg(site.dir.path().join("site.yml"))
        .output()
        .unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    let expected = [
        "site.yml:3:16: a value is undefined",
        "hint: `hostvars` has no host `three`",
        "site.yml:4:16: a value is undefined",
        "hint: `hostvars['two']` has no `ipp`; it holds the host's inventory variables only",
        "site.yml:5:16: `cmd` contains a secret",
        "3 problems found",
    ];
    let mut at = 0;
    for text in expected {
        let found = err[at..].find(text);
        assert!(found.is_some(), "missing {text:?} in order in:\n{err}");
        at += found.unwrap_or(0);
    }
}

static SYSTEMD_LAB: std::sync::RwLock<()> = std::sync::RwLock::new(());
static FAKE_DOCKER: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct LabSite {
    agents: tempfile::TempDir,
    site: tempfile::TempDir,
}

impl LabSite {
    fn new(playbook: &str) -> Self {
        Self::on("ember-target", playbook)
    }

    fn on(host: &str, playbook: &str) -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let agent = root.join("target/x86_64-unknown-linux-musl/debug/ember-agent");
        assert!(agent.is_file(), "build it first: lab/lab.sh agent");
        let agents = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(&agent, agents.path().join("ember-agent-x86_64")).unwrap();
        let modules = agent.with_file_name("ember-agent-wasm");
        if modules.is_file() {
            std::os::unix::fs::symlink(&modules, agents.path().join("ember-agent-wasm-x86_64"))
                .unwrap();
        }
        let site = tempfile::tempdir().unwrap();
        let config = root.join("lab/.state/ssh_config").canonicalize().unwrap();
        write(site.path(), "hosts.yml", "all:\n  hosts:\n    lab:\n");
        write(
            site.path(),
            "ember.yml",
            "id: 00000000-0000-4000-8000-1ab000000001\n",
        );
        write(
            site.path(),
            "host_vars/lab.yml",
            &format!(
                "connection:\n  host: {host}\n  ssh_options: [-F, '{}']\n",
                config.display()
            ),
        );
        write(site.path(), "site.yml", playbook);
        Self { agents, site }
    }

    fn run(&self, flags: &[&str]) -> (bool, String, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_ember"))
            .arg("-i")
            .arg(self.site.path().join("hosts.yml"))
            .arg("run")
            .arg("-v")
            .arg(self.site.path().join("site.yml"))
            .args(flags)
            .env("EMBER_AGENT_DIR", self.agents.path())
            .output()
            .unwrap();
        (
            output.status.success(),
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    }
}

const PROBE_PACKAGE: &str = "package: probe
version: 0.1.0
interface: 1
modules:
  files:
    args:
      path: path
      content: str
    result:
      before: any
    capabilities:
      write: ['{path}']
  exec:
    args:
      argv: {type: list, of: str}
    result:
      code: int
      stdout: str
    capabilities:
      run: [echo]
      run_while_checking: [echo hi]
";

fn with_lab_package(lab: &LabSite, name: &str) {
    let built = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../modules")
        .join(name);
    assert!(
        built.join("module.wasm").is_file(),
        "build the packages first: modules/build.sh"
    );
    let dir = lab.site.path().join("packages").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["module.yml", "module.wasm"] {
        std::fs::copy(built.join(file), dir.join(file)).unwrap();
    }
    let settings = lab.site.path().join("ember.yml");
    let text = std::fs::read_to_string(&settings).unwrap();
    let heading = if text.contains("\nmodules:\n") {
        ""
    } else {
        "modules:\n"
    };
    std::fs::write(
        settings,
        format!("{text}{heading}  {name}: {{path: packages/{name}}}\n"),
    )
    .unwrap();
}

fn mysql_play(password: &str, state: &str) -> String {
    format!(
        "- hosts: lab
  become: true
  tasks:
    - mysql.db:
        name: ember_app
        encoding: utf8mb4
        collation: utf8mb4_unicode_ci
        state: {state}
    - mysql.user:
        name: ember_app
        plugin: caching_sha2_password
        password: {password}
        priv: 'ember_app.*:ALL'
        state: {state}
    - mysql.user:
        name: ember_old
        plugin: mysql_native_password
        password: {password}
        update_password: on_create
        state: {state}
    - mysql.user:
        name: ember_plain
        password: {password}
        state: {state}
    - mysql.db:
        name: ember_tcp
        state: {state}
        login_host: mysql
        login_password: lab
    - mysql.user:
        name: ember_exporter
        plugin: auth_socket
        priv: '*.*:PROCESS,REPLICATION CLIENT/performance_schema.*:SELECT'
        state: {state}
      register: exporter
    - assert:
        that:
          - exporter.user == 'ember_exporter'
          - exporter.host == 'localhost'
"
    )
}

fn compose_play(images: &[&str], state: &str, restart: bool) -> String {
    let services: String = images
        .iter()
        .map(|image| format!("  {image}:\\n    image: {image}\\n"))
        .collect();
    let restart = if restart {
        "    - docker.compose:
        project_src: /srv/ember-compose
        state: restarted
        services: [web]
"
    } else {
        ""
    };
    format!(
        "- hosts: lab
  become: true
  tasks:
    - file:
        path: /srv/ember-compose
        state: directory
    - copy:
        dest: /srv/ember-compose/compose.yml
        content: \"services:\\n{services}\"
    - docker.compose:
        project_src: /srv/ember-compose
        state: {state}
        pull: missing
        remove_orphans: true
{restart}"
    )
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn docker_compose_drives_compose_in_the_lab() {
    let _docker = FAKE_DOCKER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    lab_ssh(
        "ember-target",
        "sudo -n rm -rf /srv/ember-compose /tmp/fake-docker",
    );
    let lab = LabSite::new(&compose_play(&["web", "db"], "present", false));
    with_lab_package(&lab, "docker");
    let run = |play: String, flags: &[&str]| {
        write(lab.site.path(), "site.yml", &play);
        let (ok, out, err) = lab.run(flags);
        assert!(ok, "{out}{err}");
        out
    };
    let out = run(compose_play(&["web", "db"], "present", false), &["--check"]);
    assert!(out.contains("would be changed by an earlier task"), "{out}");
    let out = run(compose_play(&["web", "db"], "present", false), &[]);
    assert!(out.contains("changed 3"), "{out}");
    assert!(
        lab_ssh("ember-target", "cat /tmp/fake-docker/calls").contains(
            "compose --project-directory /srv/ember-compose up --detach --no-color --pull missing --remove-orphans"
        )
    );
    let out = run(compose_play(&["web", "db"], "present", false), &["--check"]);
    assert!(out.contains("changed 0"), "{out}");
    let out = run(compose_play(&["web", "db"], "present", false), &[]);
    assert!(out.contains("changed 0"), "{out}");
    let state = "/tmp/fake-docker";
    lab_ssh(
        "ember-target",
        &format!(
            "sudo -n sh -c 'cd {state} && cp images/db db.image && echo sha256:newer > images/db && sed -i s/running/exited/ projects/ember-compose/web'"
        ),
    );
    let out = run(compose_play(&["web", "db"], "present", false), &["--check"]);
    assert!(out.contains("changed 1"), "{out}");
    assert!(
        out.contains("start container `ember-compose-web-1`"),
        "{out}"
    );
    assert!(
        out.contains("recreate container `ember-compose-db-1`"),
        "{out}"
    );
    lab_ssh(
        "ember-target",
        &format!(
            "sudo -n sh -c 'cd {state} && mv db.image images/db && sed -i s/exited/running/ projects/ember-compose/web'"
        ),
    );
    let out = run(compose_play(&["web"], "present", true), &[]);
    assert!(out.contains("changed 3"), "{out}");
    assert!(out.contains("remove container"), "{out}");
    let out = run(compose_play(&["web"], "absent", false), &[]);
    assert!(out.contains("changed 1"), "{out}");
    lab_ssh(
        "ember-target",
        "sudo -n rm -rf /srv/ember-compose /tmp/fake-docker",
    );
}

fn compose_files_play(recreate: &str, actions: &str) -> String {
    format!(
        "- hosts: lab
  become: true
  tasks:
    - file:
        path: /srv/ember-files
        state: directory
    - copy:
        dest: /srv/ember-files/.env
        content: \"COMPOSE_FILE=app.yml\\n\"
    - copy:
        dest: /srv/ember-files/app.yml
        content: \"services:\\n  web:\\n    image: web\\n\"
    - docker.compose:
        project_src: /srv/ember-files
        recreate: {recreate}
        wait: true
        timeout: 5
      register: deployed
    - assert:
        that:
          - \"(deployed.actions | selectattr('kind', 'equalto', 'container') | map(attribute='action') | list) == {actions}\"
"
    )
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn docker_compose_reads_its_files_from_the_env_file_and_recreates_on_request() {
    let _docker = FAKE_DOCKER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    lab_ssh(
        "ember-target",
        "sudo -n rm -rf /srv/ember-files /tmp/fake-docker",
    );
    let lab = LabSite::new(&compose_files_play("auto", "[]"));
    with_lab_package(&lab, "docker");
    let run = |play: String, flags: &[&str]| {
        write(lab.site.path(), "site.yml", &play);
        let (ok, out, err) = lab.run(flags);
        assert!(ok, "{out}{err}");
        out
    };
    let out = run(compose_files_play("auto", "[]"), &["--check"]);
    assert!(out.contains("would be changed by an earlier task"), "{out}");
    let out = run(compose_files_play("auto", "['create', 'start']"), &[]);
    assert!(
        out.contains("create container `ember-files-web-1`"),
        "{out}"
    );
    let out = run(compose_files_play("auto", "[]"), &[]);
    assert!(out.contains("changed 0"), "{out}");
    let out = run(compose_files_play("always", "['recreate']"), &["--check"]);
    assert!(out.contains("changed 1"), "{out}");
    let out = run(compose_files_play("always", "['recreate', 'start']"), &[]);
    assert!(out.contains("changed 1"), "{out}");
    assert!(
        lab_ssh("ember-target", "cat /tmp/fake-docker/calls").contains(
            "compose --project-directory /srv/ember-files up --detach --no-color --force-recreate --wait --timeout 5"
        )
    );
    let out = run(compose_files_play("never", "[]"), &[]);
    assert!(out.contains("changed 0"), "{out}");
    lab_ssh(
        "ember-target",
        "sudo -n rm -rf /srv/ember-files /tmp/fake-docker",
    );
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn mysql_users_and_databases_reach_the_lab_server() {
    let flushed = Command::new("docker")
        .args([
            "exec",
            "ember-lab-mysql-1",
            "mysql",
            "-h127.0.0.1",
            "-uroot",
            "-plab",
            "-e",
            "FLUSH PRIVILEGES",
        ])
        .output()
        .unwrap();
    assert!(
        flushed.status.success(),
        "{}",
        String::from_utf8_lossy(&flushed.stderr)
    );
    let lab = LabSite::new(&mysql_play("one", "absent"));
    with_lab_package(&lab, "mysql");
    let run = |play: String, flags: &[&str]| {
        write(lab.site.path(), "site.yml", &play);
        let (ok, out, err) = lab.run(flags);
        assert!(ok, "{out}{err}");
        out
    };
    run(mysql_play("one", "absent"), &[]);
    for _ in 0..2 {
        let out = run(mysql_play("one", "present"), &["--check"]);
        assert!(out.contains("changed 6"), "{out}");
    }
    let out = run(mysql_play("one", "present"), &[]);
    assert!(out.contains("changed 6"), "{out}");
    let out = run(mysql_play("one", "present"), &[]);
    assert!(out.contains("changed 0"), "{out}");
    let out = run(mysql_play("two", "present"), &[]);
    assert!(out.contains("changed 2"), "{out}");
    let out = run(mysql_play("two", "absent"), &[]);
    assert!(out.contains("changed 6"), "{out}");
    let out = run(mysql_play("two", "absent"), &[]);
    assert!(out.contains("changed 0"), "{out}");
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn cron_jobs_and_variables_reach_the_lab_crontabs() {
    let _systemd = SYSTEMD_LAB
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let play = |state: &str| {
        format!(
            "- hosts: lab
  tasks:
    - cron.env:
        name: MAILTO
        value: ops
        state: {state}
    - cron.job:
        name: backup
        minute: '30'
        hour: '2'
        job: /usr/local/bin/backup
        state: {state}
    - cron.job:
        name: rotate
        special_time: daily
        user: root
        cron_file: ember-lab
        job: /usr/local/bin/rotate
        state: {state}
      become: true
"
        )
    };
    let lab = LabSite::on("ember-systemd", &play("present"));
    with_lab_package(&lab, "cron");
    let tables = || {
        lab_ssh(
            "ember-systemd",
            "crontab -l; sudo -n cat /etc/cron.d/ember-lab",
        )
    };
    let before = tables();
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(ok && out.contains("changed 3"), "{out}{err}");
    assert_eq!(tables(), before);
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 3"), "{out}{err}");
    let after = tables();
    assert!(
        after.contains("MAILTO=ops\n#Ember: backup\n30 2 * * * /usr/local/bin/backup\n"),
        "{after}"
    );
    assert!(
        after.contains("#Ember: rotate\n@daily root /usr/local/bin/rotate\n"),
        "{after}"
    );
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 0"), "{out}{err}");
    write(lab.site.path(), "site.yml", &play("absent"));
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 3"), "{out}{err}");
    let gone = tables();
    assert!(
        !gone.contains("Ember") && !gone.contains("MAILTO"),
        "{gone}"
    );
    assert!(gone.contains("No such file"), "{gone}");
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 0"), "{out}{err}");
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn kernel_modules_are_kept_loaded_at_boot() {
    let _systemd = SYSTEMD_LAB
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let play = |name: &str, persistent: &str| {
        format!(
            "- hosts: lab
  become: true
  tasks:
    - kernel.module:
        name: {name}
        params: redirect_dir=on
        persistent: {persistent}
      register: probed
    - assert:
        that: probed.loaded
"
        )
    };
    let lab = LabSite::on("ember-systemd", &play("overlay", "present"));
    with_lab_package(&lab, "kernel");
    let files = || {
        lab_ssh(
            "ember-systemd",
            "cat /etc/modules-load.d/overlay.conf /etc/modprobe.d/overlay.conf",
        )
    };
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(ok && out.contains("changed 1"), "{out}{err}");
    assert!(files().contains("No such file"));
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 1"), "{out}{err}");
    assert_eq!(files(), "overlay\noptions overlay redirect_dir=on\n");
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 0"), "{out}{err}");
    write(lab.site.path(), "site.yml", &play("overlay", "absent"));
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 1"), "{out}{err}");
    assert!(files().contains("No such file"));
    write(
        lab.site.path(),
        "site.yml",
        &play("ember_lab_missing", "disabled"),
    );
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(
        ok && out.contains("load the kernel module `ember_lab_missing`"),
        "{out}{err}"
    );
    let (ok, out, err) = lab.run(&[]);
    assert!(
        !ok && out.contains("`modprobe ember_lab_missing redirect_dir=on` failed"),
        "{out}{err}"
    );
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn locales_are_generated_and_removed() {
    let _systemd = SYSTEMD_LAB
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let play = |state: &str| {
        format!(
            "- hosts: lab
  become: true
  tasks:
    - locale.generate:
        name: de_DE.UTF-8
        state: {state}
"
        )
    };
    let lab = LabSite::on("ember-systemd", &play("present"));
    with_lab_package(&lab, "locale");
    let listed = || lab_ssh("ember-systemd", "locale -a").contains("de_DE.utf8");
    assert!(!listed());
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(ok && out.contains("changed 1"), "{out}{err}");
    assert!(!listed());
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 1"), "{out}{err}");
    assert!(listed());
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 0"), "{out}{err}");
    write(lab.site.path(), "site.yml", &play("absent"));
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 1"), "{out}{err}");
    assert!(!listed());
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 0"), "{out}{err}");
    write(
        lab.site.path(),
        "site.yml",
        &play("present").replace("de_DE.UTF-8", "xx_XX.UTF-8"),
    );
    let (ok, out, err) = lab.run(&[]);
    assert!(
        !ok && out.contains("is not listed in `/etc/locale.gen`"),
        "{out}{err}"
    );
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn debconf_answers_are_preseeded() {
    let _systemd = SYSTEMD_LAB
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let play = |greeting: &str| {
        format!(
            "- hosts: lab
  become: true
  tasks:
    - debconf.selection:
        name: ember-lab
        question: ember-lab/greeting
        vtype: string
        value: {greeting}
    - debconf.selection:
        name: ember-lab
        question: ember-lab/enabled
        vtype: boolean
        value: true
"
        )
    };
    let ask = |question: &str| {
        lab_ssh(
            "ember-systemd",
            &format!("echo 'GET {question}' | sudo -n debconf-communicate ember-lab 2>/dev/null"),
        )
    };
    let _ = lab_ssh(
        "ember-systemd",
        "printf 'PURGE\\n' | sudo -n debconf-communicate ember-lab >/dev/null 2>&1",
    );
    let lab = LabSite::on("ember-systemd", &play("hello"));
    with_lab_package(&lab, "debconf");
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(ok && out.contains("changed 2"), "{out}{err}");
    assert!(ask("ember-lab/greeting").starts_with("10 "));
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 2"), "{out}{err}");
    assert_eq!(ask("ember-lab/greeting"), "0 hello\n");
    assert_eq!(ask("ember-lab/enabled"), "0 true\n");
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 0"), "{out}{err}");
    write(lab.site.path(), "site.yml", &play("'good day'"));
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 1"), "{out}{err}");
    assert_eq!(ask("ember-lab/greeting"), "0 good day\n");
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn known_hosts_are_found_by_openssh() {
    let _systemd = SYSTEMD_LAB
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";
    let play = |state: &str| {
        format!(
            "- hosts: lab
  tasks:
    - ssh.known_host:
        name: git.example.org
        key: {key}
        path: /tmp/ember-known-hosts
        hash_host: true
        state: {state}
    - ssh.known_host:
        name: '[git.example.org]:2222'
        key: {key}
        state: {state}
      become: true
"
        )
    };
    let _ = lab_ssh(
        "ember-systemd",
        "rm -f /tmp/ember-known-hosts; sudo -n rm -f /etc/ssh/ssh_known_hosts",
    );
    let lab = LabSite::on("ember-systemd", &play("present"));
    with_lab_package(&lab, "ssh");
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 2"), "{out}{err}");
    let found = lab_ssh(
        "ember-systemd",
        "ssh-keygen -F git.example.org -f /tmp/ember-known-hosts; ssh-keygen -F '[git.example.org]:2222' -f /etc/ssh/ssh_known_hosts",
    );
    assert_eq!(
        found.matches("Host git.example.org found").count(),
        1,
        "{found}"
    );
    assert!(
        found.contains("Host [git.example.org]:2222 found"),
        "{found}"
    );
    assert!(!lab_ssh("ember-systemd", "cat /tmp/ember-known-hosts").contains("git.example.org"));
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 0"), "{out}{err}");
    write(lab.site.path(), "site.yml", &play("absent"));
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 2"), "{out}{err}");
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 0"), "{out}{err}");
    let _ = lab_ssh(
        "ember-systemd",
        "rm -f /tmp/ember-known-hosts; sudo -n rm -f /etc/ssh/ssh_known_hosts",
    );
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn git_checkouts_follow_branches_and_tags() {
    let _systemd = SYSTEMD_LAB
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let commit = |text: &str| {
        lab_ssh(
            "ember-systemd",
            &format!(
                "cd /tmp/ember-work && echo {text} > file && git add file && git -c user.name=lab -c user.email=lab@example.org commit -qm {text} && git push -q origin HEAD:main --tags 2>&1"
            ),
        )
    };
    lab_ssh(
        "ember-systemd",
        "rm -rf /tmp/ember-src.git /tmp/ember-work /tmp/ember-checkout && git init -q --bare -b main /tmp/ember-src.git && git clone -q /tmp/ember-src.git /tmp/ember-work 2>/dev/null; cd /tmp/ember-work && git checkout -q -b main",
    );
    commit("one");
    lab_ssh(
        "ember-systemd",
        "cd /tmp/ember-work && git tag v1 && git push -q origin v1",
    );
    let play = |version: &str, force: bool| {
        format!(
            "- hosts: lab
  tasks:
    - git.repo:
        repo: /tmp/ember-src.git
        dest: /tmp/ember-checkout
        version: {version}
        force: {force}
      register: checkout
    - debug:
        msg: '{{{{ checkout.before }}}} -> {{{{ checkout.after }}}}'
"
        )
    };
    let content = || lab_ssh("ember-systemd", "cat /tmp/ember-checkout/file");
    let lab = LabSite::on("ember-systemd", &play("main", false));
    with_lab_package(&lab, "git");
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(ok && out.contains("changed 1"), "{out}{err}");
    assert!(content().contains("No such file"));
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 1"), "{out}{err}");
    assert_eq!(content(), "one\n");
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 0"), "{out}{err}");
    commit("two");
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(ok && out.contains("changed 1"), "{out}{err}");
    assert_eq!(content(), "one\n");
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 1"), "{out}{err}");
    assert_eq!(content(), "two\n");
    assert_eq!(
        lab_ssh(
            "ember-systemd",
            "git -C /tmp/ember-checkout rev-parse --abbrev-ref HEAD"
        ),
        "main\n"
    );
    write(lab.site.path(), "site.yml", &play("v1", false));
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 1"), "{out}{err}");
    assert_eq!(content(), "one\n");
    lab_ssh("ember-systemd", "echo local > /tmp/ember-checkout/file");
    write(lab.site.path(), "site.yml", &play("main", false));
    let (ok, out, err) = lab.run(&[]);
    assert!(!ok && out.contains("has local changes"), "{out}{err}");
    write(lab.site.path(), "site.yml", &play("main", true));
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 1"), "{out}{err}");
    assert_eq!(content(), "two\n");
    lab_ssh(
        "ember-systemd",
        "rm -rf /tmp/ember-src.git /tmp/ember-work /tmp/ember-checkout",
    );
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn external_modules_run_on_the_host_within_their_capabilities() {
    let path = format!("/tmp/ember-probe-{}.conf", std::process::id());
    let lab = LabSite::new(&format!(
        "- hosts: lab
  tasks:
    - probe.files:
        path: {path}
        content: 'on'
      register: written
    - probe.exec:
        argv: [echo, hi]
      register: said
    - assert:
        that:
          - said.code == 0
          - said.stdout == 'hi\\n'
"
    ));
    let root = lab.site.path();
    std::fs::create_dir_all(root.join("packages/probe")).unwrap();
    std::fs::write(root.join("packages/probe/module.yml"), PROBE_PACKAGE).unwrap();
    std::fs::write(root.join("packages/probe/module.wasm"), probe_module()).unwrap();
    let id = std::fs::read_to_string(root.join("ember.yml")).unwrap();
    std::fs::write(
        root.join("ember.yml"),
        format!("{id}modules:\n  probe: {{path: packages/probe}}\n"),
    )
    .unwrap();
    lab_ssh("ember-target", &format!("rm -f {path}"));

    let (ok, out, err) = lab.run(&["--check"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("changed 1"), "{out}");
    assert_eq!(
        lab_ssh("ember-target", &format!("test -e {path} && echo there")),
        ""
    );

    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("changed 1"), "{out}");
    assert_eq!(
        lab_ssh("ember-target", &format!("stat -c %a {path}; cat {path}")),
        "640\non"
    );

    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("changed 0"), "{out}");
    lab_ssh("ember-target", &format!("rm -f {path}"));
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn delegation_uri_environment_and_rescue_work_over_ssh() {
    let marker = tempfile::NamedTempFile::new().unwrap();
    let (base, hits) = http_server(b"pong");
    let lab = LabSite::new(&format!(
        "- hosts: lab
  tasks:
    - stat:
        path: {marker}
      delegate_to: localhost
      register: here
    - stat:
        path: {marker}
      register: there
    - uri:
        url: {base}/ping
        return_content: true
      delegate_to: localhost
      register: ping
    - command: sh -c 'echo $GREETING'
      environment:
        GREETING: hello
      register: greeting
      changed_when: false
    - block:
        - command: 'false'
      rescue:
        - command: echo rescued
          register: rescued
          changed_when: false
    - command: echo real
      check_mode: false
      register: real
      changed_when: false
    - assert:
        that:
          - here.stat.exists
          - not there.stat.exists
          - ping.status == 200
          - ping.content == 'pong'
          - real.stdout == 'real'
    - assert:
        that:
          - greeting.stdout == 'hello'
          - rescued.stdout == 'rescued'
      when: not check_mode
",
        marker = marker.path().display()
    ));
    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("rescued 1"), "{out}");
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(ok, "{out}{err}");
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn accounts_sources_blocks_and_drop_ins_reach_the_systemd_lab() {
    let _systemd = SYSTEMD_LAB
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let key =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEmberLabTestKeyOnlyForTheLabNotRealAAAAAAA ember@lab";
    let setup = format!(
        "- hosts: lab
  become: true
  tasks:
    - group:
        name: ember_test_g
        system: true
    - user:
        name: ember_test_u
        group: ember_test_g
        groups: [adm]
        shell: /usr/sbin/nologin
        system: true
    - authorized_key:
        user: ember_test_u
        key: {key}
        key_options: no-agent-forwarding
    - hostname:
        name: ember-lab-renamed
    - blockinfile:
        path: /etc/ember-test.conf
        create: true
        marker: '# {{mark}} ember test'
        block: |
          one
          two
    - apt_repository:
        repo: deb [signed-by=/usr/share/keyrings/debian-archive-keyring.gpg] http://deb.debian.org/debian bookworm-backports main
        filename: ember-test
        update_cache: false
    - copy:
        dest: /etc/systemd/system/ember-test.service
        content: |
          [Service]
          ExecStart=/bin/sleep infinity
    - systemd:
        name: ember-test
        state: started
    - file:
        path: /etc/systemd/system/ember-test.service.d
        state: directory
    - copy:
        dest: /etc/systemd/system/ember-test.service.d/10-env.conf
        content: |
          [Service]
          Environment=EMBER_TEST=dropin
      notify: restart
    - command: systemctl show ember-test -p Environment
      register: environment
      changed_when: false
  handlers:
    - name: restart
      systemd:
        name: ember-test
        state: restarted
"
    );
    let lab = LabSite::on("ember-systemd", &setup);
    let first = lab.run(&[]);
    let second = lab.run(&[]);
    let inspect = lab_ssh(
        "ember-systemd",
        "id ember_test_u; hostname; cat /etc/hostname; sudo cat /etc/ember-test.conf /etc/apt/sources.list.d/ember-test.list ~ember_test_u/.ssh/authorized_keys; sudo stat -c '%U %a' ~ember_test_u/.ssh/authorized_keys; systemctl show ember-test -p Environment",
    );
    let cleanup = LabSite::on(
        "ember-systemd",
        "- hosts: lab
  become: true
  tasks:
    - systemd:
        name: ember-test
        state: stopped
    - file:
        path: '{{ item }}'
        state: absent
      loop:
        - /etc/systemd/system/ember-test.service.d
        - /etc/systemd/system/ember-test.service
        - /etc/ember-test.conf
    - command: systemctl daemon-reload
    - user:
        name: ember_test_u
        state: absent
        remove: true
    - group:
        name: ember_test_g
        state: absent
    - apt_repository:
        repo: deb [signed-by=/usr/share/keyrings/debian-archive-keyring.gpg] http://deb.debian.org/debian bookworm-backports main
        filename: ember-test
        state: absent
        update_cache: false
    - hostname:
        name: lab-systemd
",
    )
    .run(&[]);
    let (ok, out, err) = first;
    assert!(ok, "{out}{err}");
    assert!(out.contains("ok 1  changed 11  skipped 0"), "{out}");
    let (ok, out, err) = second;
    assert!(ok, "{out}{err}");
    assert!(out.contains("changed 0"), "{out}");
    for expected in [
        "groups=",
        "(ember_test_g),4(adm)",
        "ember-lab-renamed\nember-lab-renamed\n",
        "# BEGIN ember test\none\ntwo\n# END ember test\n",
        "deb [signed-by=/usr/share/keyrings/debian-archive-keyring.gpg] http://deb.debian.org/debian bookworm-backports main\n",
        &format!("no-agent-forwarding {key}\n"),
        "ember_test_u 600",
        "Environment=EMBER_TEST=dropin",
    ] {
        assert!(
            inspect.contains(expected),
            "missing {expected:?} in:\n{inspect}"
        );
    }
    let (ok, out, err) = cleanup;
    assert!(ok, "{out}{err}");
    let after = lab_ssh(
        "ember-systemd",
        "hostname; id ember_test_u 2>&1; ls /etc/apt/sources.list.d /etc/ember-test.conf 2>&1",
    );
    assert!(after.starts_with("lab-systemd\n"), "{after}");
    assert!(after.contains("no such user"), "{after}");
    assert!(!after.contains("ember-test.list"), "{after}");
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn reboot_waits_for_the_systemd_lab_to_come_back() {
    let _systemd = SYSTEMD_LAB
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let started = || lab_ssh("ember-systemd", "cut -d' ' -f22 /proc/1/stat");
    let before = started();
    let lab = LabSite::on(
        "ember-systemd",
        "- hosts: lab
  become: true
  tasks:
    - reboot:
        reboot_timeout: 120
      register: restart
    - assert:
        that:
          - restart.rebooted
          - restart.elapsed >= 0
          - restart.boot is not defined
    - command: id -un
      changed_when: false
",
    );
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(ok, "{out}{err}");
    assert_eq!(started(), before);
    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("ok 2  changed 1"), "{out}");
    assert_ne!(started(), before);
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn a_jump_host_is_logged_into_once_and_shared() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let state = root.join("lab/.state").canonicalize().unwrap();
    let _systemd = SYSTEMD_LAB
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let lab = LabSite::new(
        "- hosts: all\n  tasks:\n    - command: cat /proc/1/comm\n      changed_when: false\n",
    );
    let site = lab.site.path();
    let sockets = tempfile::tempdir().unwrap();
    let config = site.join("ssh_config");
    write(
        site,
        "ssh_config",
        &format!(
            "Host ember-jumped
  HostName systemd
  ProxyJump ember-target
  HostKeyAlias [127.0.0.1]:2202
Host *
  User ops
  IdentityFile {state}/lab_key
  IdentitiesOnly yes
  UserKnownHostsFile {state}/known_hosts
  StrictHostKeyChecking yes
  ControlMaster auto
  ControlPath {sockets}/%C
  ControlPersist 5
Host ember-target
  HostName 127.0.0.1
  Port 2201
  ProxyCommand sh -c 'echo >> {sockets}/logins; exec nc %h %p'
",
            state = state.display(),
            sockets = sockets.path().display()
        ),
    );
    write(site, "hosts.yml", "all:\n  hosts:\n    lab:\n    jumped:\n");
    for (host, name) in [("lab", "ember-target"), ("jumped", "ember-jumped")] {
        write(
            site,
            &format!("host_vars/{host}.yml"),
            &format!(
                "connection:\n  host: {name}\n  ssh_options: [-F, '{}']\n",
                config.display()
            ),
        );
    }
    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("| systemd"), "{out}");
    let logins = std::fs::read_to_string(sockets.path().join("logins")).unwrap();
    assert_eq!(logins.lines().count(), 1, "{out}{err}");
}

fn untimed(out: &str) -> String {
    out.lines()
        .map(|line| match line.rsplit_once("  ") {
            Some((head, time))
                if (line.starts_with("task ") || line.starts_with("handler "))
                    && time.ends_with(" s") =>
            {
                head
            }
            _ => line,
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

fn lab_ssh(host: &str, script: &str) -> String {
    let output = std::process::Command::new("ssh")
        .arg("-F")
        .arg(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../lab/.state/ssh_config")
                .canonicalize()
                .unwrap(),
        )
        .arg(host)
        .arg(script)
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn become_runs_tasks_as_other_users_in_the_lab() {
    let lab = LabSite::new(
        "- hosts: lab
  become: true
  vars:
    someone: nobody
  tasks:
    - command: id -un
      register: plain
      changed_when: false
    - command: id -un
      become_user: '{{ someone }}'
      register: other
      changed_when: false
    - command: id -un
      become: false
      register: own
      changed_when: false
    - block:
        - command: id -un
          register: inner
          changed_when: false
      become_user: '{{ plain.stdout | replace(\"root\", \"daemon\") }}'
    - command:
        argv: [test, '{{ [plain.stdout, other.stdout, own.stdout, inner.stdout] | join(\",\") }}', '=', 'root,nobody,ops,daemon']
      changed_when: false
",
    );
    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("  lab  ok 5  changed 0"), "{out}");
    let listing = std::process::Command::new("ssh")
        .arg("-F")
        .arg(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../lab/.state/ssh_config")
                .canonicalize()
                .unwrap(),
        )
        .arg("ember-target")
        .arg("stat -c '%U %a %n' /var/cache/ember /var/cache/ember/agent-*")
        .output()
        .unwrap();
    let listing = String::from_utf8(listing.stdout).unwrap();
    let lines: Vec<&str> = listing.lines().collect();
    assert!(lines.len() >= 2, "{listing}");
    assert_eq!(lines[0], "root 755 /var/cache/ember");
    assert!(
        lines[1..].iter().all(|line| line.starts_with("root 755 ")),
        "{listing}"
    );
}

#[test]
fn check_reports_become_mistakes() {
    let site = Site::new(
        "- hosts: one
  become: yes please
  tasks:
    - command: 'true'
      become_user: -rf
    - command: 'true'
      become: true
      become_method: pbrun
    - command: 'true'
      become: true
      become_user: '{{ [1] }}'
    - command: 'true'
      become: true
      become_user: '{{ \"bad name\" }}'
",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_ember"))
        .arg("-i")
        .arg(site.dir.path().join("hosts.yml"))
        .arg("check")
        .arg(site.dir.path().join("site.yml"))
        .output()
        .unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    let expected = [
        "site.yml:2:11: `become` must be true or false",
        "site.yml:5:20: `-rf` is not a user name",
        "site.yml:8:22: `become_method` must be sudo, doas or su",
        "site.yml:11:20: `become_user` must be a user name",
        "site.yml:14:20: `bad name` is not a user name",
        "5 problems found",
    ];
    let mut at = 0;
    for text in expected {
        let found = err[at..].find(text);
        assert!(found.is_some(), "missing {text:?} in order in:\n{err}");
        at += found.unwrap_or(0);
    }
}

fn tarball(dir: &Path, name: &str, files: &[(&str, &str)]) -> &'static [u8] {
    let work = tempfile::tempdir().unwrap();
    for (path, content) in files {
        write(work.path(), path, content);
    }
    let archive = dir.join(name);
    let made = Command::new("tar")
        .arg("--mode=go-w")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(work.path())
        .args(files.iter().map(|(path, _)| *path))
        .status()
        .unwrap();
    assert!(made.success());
    Box::leak(std::fs::read(&archive).unwrap().into_boxed_slice())
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn downloads_and_archives_reach_the_lab() {
    let gateway = Command::new("docker")
        .args([
            "network",
            "inspect",
            "ember-lab_default",
            "--format",
            "{{range .IPAM.Config}}{{.Gateway}}{{end}}",
        ])
        .output()
        .unwrap();
    let gateway = String::from_utf8(gateway.stdout).unwrap().trim().to_owned();
    let work = tempfile::tempdir().unwrap();
    let tool = tarball(
        work.path(),
        "tool.tar.gz",
        &[
            ("tool-1.0/bin/tool", "#!/bin/sh\necho tool\n"),
            ("tool-1.0/VERSION", "1.0\n"),
        ],
    );
    let (base, hits) = http_server_on(&gateway, tool);
    let lab = LabSite::new(&format!(
        "- hosts: lab
  become: true
  tasks:
    - file:
        path: /opt/ember-test/tool
        state: directory
    - file:
        path: /opt/ember-test/release
        state: directory
    - get_url:
        url: {base}/tool.tar.gz
        dest: /opt/ember-test/tool.tar.gz
        checksum: sha256:{}
    - unarchive:
        src: /opt/ember-test/tool.tar.gz
        dest: /opt/ember-test/tool
        remote_src: true
        strip_components: 1
        owner: ops
    - unarchive:
        src: release.tar.gz
        dest: /opt/ember-test/release
",
        sha256_hex(tool)
    ));
    std::fs::create_dir(lab.site.path().join("files")).unwrap();
    tarball(
        &lab.site.path().join("files"),
        "release.tar.gz",
        &[("VERSION", "2.0\n")],
    );
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(ok, "{out}{err}");
    let (ok, out, err) = lab.run(&["--diff"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("  lab  ok 0  changed 5  skipped 0"), "{out}");
    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("  lab  ok 5  changed 0  skipped 0"), "{out}");
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    let owner = Command::new("docker")
        .args([
            "exec",
            "ember-lab-target-1",
            "stat",
            "-c",
            "%U %a",
            "/opt/ember-test/tool/bin/tool",
            "/root/.cache/ember/files",
        ])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&owner.stdout),
        "ops 644\nroot 700\n"
    );
    write(
        lab.site.path(),
        "site.yml",
        "- hosts: lab
  become: true
  tasks:
    - file:
        path: /opt/ember-test
        state: absent
",
    );
    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn sysctl_and_timezone_change_the_lab() {
    let lab = LabSite::new(
        "- hosts: lab
  become: true
  tasks:
    - sysctl:
        name: vm.swappiness
        value: 10
        sysctl_file: /etc/sysctl.d/90-ember-test.conf
        reload: false
    - timezone:
        name: Europe/Berlin
",
    );
    let (ok, out, err) = lab.run(&["--check", "--diff"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("    ~ set the timezone to `Europe/Berlin` (was Etc/UTC)\n"),
        "{out}"
    );
    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("  lab  ok 0  changed 2  skipped 0"), "{out}");
    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("  lab  ok 2  changed 0  skipped 0"), "{out}");
    write(
        lab.site.path(),
        "site.yml",
        "- hosts: lab
  tasks:
    - timezone:
        name: Etc/UTC
      become: true
    - sysctl:
        name: vm.swappiness
        state: absent
        sysctl_file: /etc/sysctl.d/90-ember-test.conf
      become: true
    - sysctl:
        name: vm.swappiness
        value: 1
        sysctl_set: true
        sysctl_file: /etc/sysctl.d/90-ember-test.conf
",
    );
    let (ok, out, _) = lab.run(&[]);
    assert!(!ok);
    assert!(out.contains("  lab  changed\n"), "{out}");
    assert!(out.contains("(run the task with `become: true`)"), "{out}");
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn apt_installs_and_removes_packages_in_the_lab() {
    let lab = LabSite::new(
        "- hosts: lab
  become: true
  tasks:
    - file:
        path: /tmp/ember-deb/pkg/DEBIAN
        state: directory
    - copy:
        dest: /tmp/ember-deb/pkg/DEBIAN/control
        content: |
          Package: ember-probe
          Version: 1.0
          Architecture: all
          Maintainer: Ember <ember@example.com>
          Description: a package for Ember's tests
    - command:
        cmd: dpkg-deb --build /tmp/ember-deb/pkg /tmp/ember-deb/ember-probe.deb
        creates: /tmp/ember-deb/ember-probe.deb
    - apt:
        deb: /tmp/ember-deb/ember-probe.deb
    - apt:
        name: ember-probe
",
    );
    let (ok, out, err) = lab.run(&["--diff"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("    + install `ember-probe` (1.0)\n"), "{out}");
    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("  lab  ok 4  changed 0  skipped 1"), "{out}");
    let missing = |before: &str| {
        format!(
            "- hosts: lab
  become: true
  tasks:{before}
    - apt:
        name: ember-no-such-package
"
        )
    };
    write(lab.site.path(), "site.yml", &missing(""));
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains(
            "  lab  skipped: the host has no package lists yet, so the packages cannot be checked\n"
        ),
        "{out}"
    );
    write(
        lab.site.path(),
        "site.yml",
        &missing("\n    - apt:\n        update_cache: true"),
    );
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("  lab  skipped: the package lists would be updated first, so the packages cannot be checked\n"),
        "{out}"
    );
    let lists = "/var/lib/apt/lists/ember-test_Packages";
    write(
        lab.site.path(),
        "site.yml",
        &missing(&format!(
            "\n    - copy:\n        content: ''\n        dest: {lists}"
        )),
    );
    let (ok, out, err) = lab.run(&[]);
    assert!(!ok, "{out}{err}");
    assert!(
        out.contains("`apt-get install ember-no-such-package` failed: Unable to locate package ember-no-such-package"),
        "{out}"
    );
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(!ok, "{out}{err}");
    assert!(
        out.contains("Unable to locate package ember-no-such-package"),
        "{out}"
    );
    write(
        lab.site.path(),
        "site.yml",
        &format!(
            "- hosts: lab
  become: true
  tasks:
    - file:
        path: {lists}
        state: absent
    - apt:
        name: [ember-probe]
        state: absent
"
        ),
    );
    let (ok, out, err) = lab.run(&["--check", "--diff"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("    - remove `ember-probe` (1.0)\n"), "{out}");
    let (_, out, _) = lab.run(&[]);
    assert!(
        untimed(&out).contains("task apt  (site.yml:7:7)\n  lab  changed"),
        "{out}"
    );
    let (_, out, _) = lab.run(&[]);
    assert!(
        untimed(&out).contains("task apt  (site.yml:7:7)\n  lab  ok"),
        "{out}"
    );
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn mount_keeps_fstab_and_mounts_in_the_lab() {
    let mount = |state: &str, extra: &str| {
        format!(
            "- hosts: lab
  become: true
  tasks:
    - mount:
        path: /mnt/ember
        state: {state}
        fstab: /tmp/ember-fstab{extra}
"
        )
    };
    let entry = "\n        src: tmpfs\n        fstype: tmpfs";
    let clean = "- hosts: lab
  become: true
  tasks:
    - file:
        path: '{{ item }}'
        state: absent
      loop: [/mnt/ember, /tmp/ember-fstab]
";
    let lab = LabSite::new(clean);
    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
    write(lab.site.path(), "site.yml", &mount("present", entry));
    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("    + add /mnt/ember to /tmp/ember-fstab (tmpfs tmpfs defaults)\n"),
        "{out}"
    );
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("  lab  ok\n"), "{out}{err}");
    write(
        lab.site.path(),
        "site.yml",
        &mount("present", &format!("{entry}\n        opts: size=1m")),
    );
    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("    ~ update /mnt/ember in /tmp/ember-fstab (opts defaults -> size=1m)\n"),
        "{out}"
    );
    write(
        lab.site.path(),
        "site.yml",
        &mount("mounted", &format!("{entry}\n        opts: size=1m")),
    );
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("    + create directory /mnt/ember\n    + mount tmpfs on /mnt/ember\n"),
        "{out}"
    );
    let (ok, out, _) = lab.run(&[]);
    assert!(!ok);
    assert!(out.contains("`mount` failed: "), "{out}");
    write(lab.site.path(), "site.yml", &mount("absent", ""));
    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("    - remove /mnt/ember from /tmp/ember-fstab\n"),
        "{out}"
    );
    write(lab.site.path(), "site.yml", clean);
    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
}

#[test]
fn assert_debug_and_fail_run_on_the_controller() {
    let site = Site::new(
        "- hosts: all
  tasks:
    - command: echo {{ inventory_hostname }}
      register: said
      changed_when: false
    - debug:
        msg: said {{ said.stdout }}
    - debug:
        var: said.rc + 1
    - debug:
        msg: \"{{ env('HOME') }}\"
    - assert:
        that:
          - said.rc == 0
          - said.stdout == inventory_hostname
        fail_msg: never shown
        success_msg: checked {{ inventory_hostname }}
    - assert:
        that: said.stdout == 'one'
        fail_msg: only one passes, not {{ inventory_hostname }}
    - fail:
        msg: stop {{ inventory_hostname }}
      when: said.stdout == 'one'
",
    );
    let (ok, out, _) = site.run();
    assert!(!ok);
    for line in [
        "  one  ok: said one\n",
        "  two  ok: said two\n",
        "  one  ok: 1\n",
        "  one  ok: hidden because it contains secrets\n",
        "  two  ok: checked two\n",
        "  two  failed: only one passes, not two (`said.stdout == 'one'` is false)\n",
        "  one  failed: stop one\n",
    ] {
        assert!(out.contains(line), "missing {line:?} in {out}");
    }
    assert!(!out.contains("never shown"), "{out}");
}

#[test]
fn check_evaluates_assertions_that_are_known_before_the_run() {
    let site = Site::new(
        "- hosts: one
  vars:
    key: short
  tasks:
    - assert:
        that:
          - key | length > 0
          - key | length >= 16
        fail_msg: the key needs 16 characters
    - command: 'true'
      register: done
    - assert:
        that: done.rc == 0
    - fail:
        msg: not on {{ inventory_hostname }}
      when: inventory_hostname == 'one'
    - fail:
      when: done.rc == 1
    - debug:
        msg: x
        var: y
    - assert:
        fail_msg: x
    - assert:
        that: x
        quiet: maybe
",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_ember"))
        .arg("-i")
        .arg(site.dir.path().join("hosts.yml"))
        .arg("check")
        .arg(site.dir.path().join("site.yml"))
        .output()
        .unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    let expected = [
        "site.yml:8:13: this assertion would fail: the key needs 16 characters (`key | length >= 16` is false)",
        "site.yml:14:7: this host would fail here: not on one",
        "site.yml:21:14: `debug` takes `msg` or `var`, not both",
        "site.yml:23:9: `assert` needs `that`",
        "site.yml:26:16: `assert` has no argument `quiet`",
        "5 problems found",
    ];
    let mut at = 0;
    for text in expected {
        let found = err[at..].find(text);
        assert!(found.is_some(), "missing {text:?} in order in:\n{err}");
        at += found.unwrap_or(0);
    }
}

#[test]
fn stat_slurp_and_find_read_the_host() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - file:
        path: '{{ out }}/rel/r1'
        state: directory
    - file:
        path: '{{ out }}/rel/r2'
        state: directory
    - copy:
        content: \"1.2.3\\n\"
        dest: '{{ out }}/VERSION'
    - stat:
        path: '{{ out }}/rel/r1'
      register: r1
    - assert:
        that: r1.stat.isdir
    - slurp:
        src: '{{ out }}/VERSION'
      register: raw
    - set_fact:
        version: \"{{ (raw.content | b64decode).split() | first }}\"
      when: raw is not skipped
    - find:
        paths: '{{ out }}/rel'
        file_type: directory
        excludes: [r2]
      register: releases
    - assert:
        that:
          - version == '1.2.3'
          - releases.files | map(attribute='path') | map('basename') | list == ['r1']
      when: raw is not skipped and releases is not skipped
",
    );
    let (ok, out, err) = site.run_with(&["--check"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("would be written by an earlier task"), "{out}");
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert!(out.contains("  one  ok 6  changed 3  skipped 0"), "{out}");
}

#[test]
fn check_knows_the_results_of_read_modules() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - stat:
        path: relative
    - slurp:
        src: /etc/hostname
      register: raw
    - debug:
        msg: '{{ raw.contnt }}'
    - find:
        paths: /etc
        file_type: socket
",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_ember"))
        .arg("-i")
        .arg(site.dir.path().join("hosts.yml"))
        .arg("check")
        .arg(site.dir.path().join("site.yml"))
        .output()
        .unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    let expected = [
        "site.yml:4:15: `path` must be absolute, not `relative`",
        "site.yml:9:14: a value is undefined",
        "`raw` has no `contnt`; it has changed, failed, skipped, skip_reason, msg, content, encoding, source",
        "site.yml:12:20: `file_type` cannot be `socket`",
        "3 problems found",
    ];
    let mut at = 0;
    for text in expected {
        let found = err[at..].find(text);
        assert!(found.is_some(), "missing {text:?} in order in:\n{err}");
        at += found.unwrap_or(0);
    }
}

#[test]
fn until_retries_a_task_until_its_condition_holds() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - command: sh -c 'n=$(cat {{ out }}/count 2>/dev/null || echo 0); n=$((n+1)); echo $n > {{ out }}/count; echo $n'
      register: counted
      changed_when: false
      until: counted.stdout == '3'
      retries: 5
      delay: 0
    - assert:
        that: counted.attempts == 3
      when: counted is not skipped
    - stat:
        path: '{{ out }}/never'
      register: never
      until: never.stat.exists
      retries: 1
      delay: 0
",
    );
    let (ok, out, _) = site.run_with(&["--check"]);
    assert!(ok, "{out}");
    assert!(
        out.contains(
            "  one  skipped: `never.stat.exists` is still false (never.stat.exists = false); the run would retry once\n"
        ),
        "{out}"
    );
    let (ok, out, _) = site.run();
    assert!(!ok);
    assert!(out.contains("  one  ok after 3 attempts\n"), "{out}");
    assert!(
        out.contains(
            "  one  command, try 1 of 6: `counted.stdout == '3'` is false\n    counted.stdout = \"1\"\n  one  command, try 2 of 6: `counted.stdout == '3'` is false\n    counted.stdout = \"2\"\n"
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "  one  stat, try 1 of 2: `never.stat.exists` is false\n    never.stat.exists = false\n"
        ),
        "{out}"
    );
    assert!(
        out.contains("  one  failed: `never.stat.exists` is still false (never.stat.exists = false) after 2 attempts\n"),
        "{out}"
    );
}

#[test]
fn until_shows_what_it_compared_on_each_try() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - command: echo a
      register: same
      changed_when: false
      until: same.rc == 0 and same.stdout == 'b'
      retries: 2
      delay: 0
      ignore_errors: true
    - command: echo a
      register: hushed
      changed_when: false
      secret: true
      until: hushed.stdout == 'b'
      retries: 1
      delay: 0
      ignore_errors: true
",
    );
    let (ok, out, _) = site.run();
    assert!(ok, "{out}");
    for expected in [
        "  one  command, try 1 of 3: `same.rc == 0 and same.stdout == 'b'` is false\n    same.rc = 0\n    same.stdout = \"a\"\n",
        "  one  command, try 2 of 3: unchanged\n",
        "(same.rc = 0, same.stdout = \"a\") after 3 attempts\n",
        "  one  command, try 1 of 2: `hushed.stdout == 'b'` is false\n    hushed.stdout = hidden\n",
    ] {
        assert!(out.contains(expected), "missing {expected:?} in {out}");
    }
}

#[test]
fn check_requires_register_for_until_and_until_for_retries() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - command: 'true'
      until: done.rc == 0
    - command: 'true'
      retries: 3
    - command: 'true'
      register: done
      until: done.rc == 0
      delay: -1
    - command: 'true'
      register: done
      until: done.atempts > 1
",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_ember"))
        .arg("-i")
        .arg(site.dir.path().join("hosts.yml"))
        .arg("check")
        .arg(site.dir.path().join("site.yml"))
        .output()
        .unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    let expected = [
        "site.yml:4:14: `until` checks the task's result, so the task needs `register`",
        "site.yml:6:16: `retries` and `delay` only work together with `until`",
        "site.yml:10:14: `delay` must be a whole number from 0 to 3600",
        "site.yml:13:14: a value is undefined",
        "`done` has no `atempts`",
        "4 problems found",
    ];
    let mut at = 0;
    for text in expected {
        let found = err[at..].find(text);
        assert!(found.is_some(), "missing {text:?} in order in:\n{err}");
        at += found.unwrap_or(0);
    }
}

fn http_server(body: &'static [u8]) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    http_server_on("127.0.0.1", body)
}

fn http_server_on(
    address: &str,
    body: &'static [u8],
) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind((address, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = std::sync::Arc::clone(&hits);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(&mut stream);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) <= 2 {
                    break;
                }
            }
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body);
        }
    });
    (format!("http://{address}:{port}"), hits)
}

#[test]
fn get_url_downloads_a_file_once() {
    let (base, hits) = http_server(b"hello");
    let site = Site::new(&format!(
        "- hosts: one
  tasks:
    - get_url:
        url: {base}/hello.txt
        dest: '{{{{ out }}}}/hello.txt'
        checksum: sha256:2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824
        mode: '0600'
      register: got
    - assert:
        that: got.checksum == '2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824'
"
    ));
    let (ok, out, err) = site.run_with(&["--check", "--diff"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains(&format!("    + download {base}/hello.txt to ")),
        "{out}"
    );
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert!(out.contains("  one  ok 1  changed 1  skipped 0"), "{out}");
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert!(out.contains("  one  ok 2  changed 0  skipped 0"), "{out}");
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn check_refuses_unsafe_downloads() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - get_url:
        url: http://example.com/tool
        dest: /usr/local/bin/tool
    - get_url:
        url: https://example.com/tool
        dest: /usr/local/bin/tool
        validate_certs: false
",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_ember"))
        .arg("-i")
        .arg(site.dir.path().join("hosts.yml"))
        .arg("check")
        .arg(site.dir.path().join("site.yml"))
        .output()
        .unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    let expected = [
        "site.yml:4:14: a plain http download needs `checksum`",
        "hint: use https, or add `checksum: sha256:<hex>`",
        "site.yml:9:25: `get_url` has no argument `validate_certs`",
        "hint: certificates are always checked; trust another CA with `ca_path`",
        "2 problems found",
    ];
    let mut at = 0;
    for text in expected {
        let found = err[at..].find(text);
        assert!(found.is_some(), "missing {text:?} in order in:\n{err}");
        at += found.unwrap_or(0);
    }
}

#[test]
fn unarchive_unpacks_a_downloaded_archive() {
    let work = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(work.path().join("tool-1.0/bin")).unwrap();
    std::fs::write(
        work.path().join("tool-1.0/bin/tool"),
        "#!/bin/sh\necho tool\n",
    )
    .unwrap();
    std::fs::write(work.path().join("tool-1.0/VERSION"), "1.0\n").unwrap();
    let made = Command::new("tar")
        .arg("-czf")
        .arg(work.path().join("tool.tar.gz"))
        .arg("-C")
        .arg(work.path())
        .arg("tool-1.0")
        .status()
        .unwrap();
    assert!(made.success());
    let bytes: &'static [u8] = Box::leak(
        std::fs::read(work.path().join("tool.tar.gz"))
            .unwrap()
            .into_boxed_slice(),
    );
    let digest: String = {
        use sha2::Digest;
        sha2::Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    };
    let (base, _) = http_server(bytes);
    let site = Site::new(&format!(
        "- hosts: one
  tasks:
    - file:
        path: '{{{{ out }}}}/tool'
        state: directory
    - get_url:
        url: {base}/tool.tar.gz
        dest: '{{{{ out }}}}/tool.tar.gz'
        checksum: sha256:{digest}
    - unarchive:
        src: '{{{{ out }}}}/tool.tar.gz'
        dest: '{{{{ out }}}}/tool'
        remote_src: true
        strip_components: 1
      register: unpacked
    - slurp:
        src: '{{{{ out }}}}/tool/VERSION'
      register: version
      when: unpacked is not skipped
"
    ));
    let (ok, out, err) = site.run_with(&["--check"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("tool.tar.gz would be written by an earlier task"),
        "{out}"
    );
    let (ok, out, err) = site.run_with(&["--diff"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("    + unpack 3 of 3 entries from /"), "{out}");
    assert!(out.contains("    + create bin/tool\n"), "{out}");
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert!(out.contains("  one  ok 4  changed 0  skipped 0"), "{out}");
}

#[test]
fn unarchive_uploads_controller_archives_once() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - file:
        path: '{{ out }}/release'
        state: directory
    - unarchive:
        src: release.tar.gz
        dest: '{{ out }}/release'
",
    );
    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("VERSION"), "2.0\n").unwrap();
    std::fs::create_dir(site.dir.path().join("files")).unwrap();
    let archive = site.dir.path().join("files/release.tar.gz");
    let made = Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(work.path())
        .arg("VERSION")
        .status()
        .unwrap();
    assert!(made.success());
    let (ok, out, err) = site.run_with(&["--check", "--diff"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("    + unpack 1 of 1 entries from files/release.tar.gz into "),
        "{out}"
    );
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert!(out.contains("  one  ok 0  changed 2  skipped 0"), "{out}");
    let cached: Vec<_> = std::fs::read_dir(site.cache.path().join("ember/files"))
        .unwrap()
        .collect();
    assert_eq!(cached.len(), 1);
    let (ok, out, err) = site.run();
    assert!(ok, "{out}{err}");
    assert!(out.contains("  one  ok 2  changed 0  skipped 0"), "{out}");
    std::fs::remove_file(&archive).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ember"))
        .arg("-i")
        .arg(site.dir.path().join("hosts.yml"))
        .arg("check")
        .arg(site.dir.path().join("site.yml"))
        .output()
        .unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    assert!(
        err.contains("site.yml:7:9: cannot find `release.tar.gz`; looked for files/release.tar.gz, release.tar.gz"),
        "{err}"
    );
}

const MYSQL_PACKAGE: &str = "package: mysql
version: 0.1.0
interface: 1
modules:
  user:
    args:
      name: str
      priv: {type: map, of: str, optional: true}
      state: {type: enum, values: [present, absent], default: present}
      fail: {type: bool, optional: true}
    result:
      user: str
      grants: {type: list, of: str}
";

fn probe_module() -> &'static [u8] {
    static WASM: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    WASM.get_or_init(|| {
        let crates = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        let target = crates.join("../target/probe");
        let status = Command::new(env!("CARGO"))
            .args([
                "build",
                "--quiet",
                "--release",
                "--target",
                "wasm32-wasip2",
                "--manifest-path",
            ])
            .arg(crates.join("ember-wasm/tests/probe/Cargo.toml"))
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .unwrap();
        assert!(
            status.success(),
            "building the probe module failed; is the wasm32-wasip2 target installed?"
        );
        std::fs::read(target.join("wasm32-wasip2/release/probe.wasm")).unwrap()
    })
}

fn with_package(site: &Site, manifest: &str) {
    let root = site.dir.path();
    std::fs::create_dir_all(root.join("packages/mysql")).unwrap();
    std::fs::write(root.join("packages/mysql/module.yml"), manifest).unwrap();
    std::fs::write(root.join("packages/mysql/module.wasm"), probe_module()).unwrap();
    let id = std::fs::read_to_string(root.join("ember.yml")).unwrap();
    std::fs::write(
        root.join("ember.yml"),
        format!("{id}modules:\n  db: {{path: packages/mysql}}\n"),
    )
    .unwrap();
}

fn check_site(site: &Site) -> (bool, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_ember"))
        .arg("-i")
        .arg(site.dir.path().join("hosts.yml"))
        .arg("check")
        .arg(site.dir.path().join("site.yml"))
        .output()
        .unwrap();
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn check_reads_external_modules_from_their_manifest() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - db.user:
        name: app
        priv: {'app.*': ALL}
      register: made
    - debug:
        msg: \"{{ made.user }} has {{ made.grants | length }} grants\"
    - debug:
        msg: \"{{ made.usr }}\"
    - db.user:
        name: app
        state: presnt
    - db.usr:
        name: x
    - dv.user:
        name: x
    - db.user:
        nmae: x
    - db.user:
        name: x
        fail: true
",
    );
    with_package(&site, MYSQL_PACKAGE);
    let (ok, _, err) = check_site(&site);
    assert!(!ok);
    let expected = [
        "site.yml:10:14: a value is undefined",
        "`made` has no `usr`; it has changed, failed, skipped, skip_reason, msg, user, grants",
        "site.yml:13:16: `state` must be one of present, absent",
        "did you mean `present`?",
        "site.yml:15:9: package `mysql` (packages/mysql) has no module `usr`",
        "did you mean `db.user`?",
        "site.yml:17:9: module `dv.user` is external, and no package is set up as `dv`",
        "did you mean `db.user`?",
        "site.yml:19:15: `db.user` has no argument `nmae`",
        "did you mean `name`?",
        "site.yml:22:15: `fail` is set",
        "hint: remove it",
        "6 problems found; nothing was run",
    ];
    let mut at = 0;
    for text in expected {
        let found = err[at..].find(text);
        assert!(found.is_some(), "missing {text:?} in order in:\n{err}");
        at += found.unwrap_or(0);
    }
}

#[test]
fn external_modules_are_checked_and_need_the_module_agent() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - db.user:
        name: app
      register: made
    - debug:
        msg: \"{{ made.user }}\"
",
    );
    with_package(&site, MYSQL_PACKAGE);
    let (ok, out, err) = check_site(&site);
    assert!(ok, "{err}");
    assert!(out.ends_with(": ok, 1 plays, 2 tasks, 1 hosts\n"), "{out}");
    let (ok, out, err) = site.run();
    assert!(!ok);
    assert!(
        out.contains(
            "one: external modules need the agent build ember-agent-wasm-<arch>, and there is none"
        ),
        "{out}{err}"
    );

    std::fs::write(
        site.dir.path().join("packages/mysql/module.yml"),
        MYSQL_PACKAGE.replace("name: str", "name: strin"),
    )
    .unwrap();
    let (ok, _, err) = check_site(&site);
    assert!(!ok);
    assert!(
        err.contains(
            "packages/mysql/module.yml:7:13: `modules.user.args.name` has unknown type `strin`"
        ),
        "{err}"
    );
}

type Files = std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>>;

struct Releases {
    base: String,
    files: Files,
    ca: tempfile::NamedTempFile,
}

fn serve_releases() -> Releases {
    use std::io::{BufRead, BufReader, Write as _};
    let made = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
    let ca = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(ca.path(), made.cert.pem()).unwrap();
    let key = rustls::pki_types::PrivateKeyDer::try_from(made.signing_key.serialize_der()).unwrap();
    let config = std::sync::Arc::new(
        rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(rustls::DEFAULT_VERSIONS)
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key)
        .unwrap(),
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!(
        "https://127.0.0.1:{}",
        listener.local_addr().unwrap().port()
    );
    let files = Files::default();
    let served = std::sync::Arc::clone(&files);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let Ok(connection) = rustls::ServerConnection::new(std::sync::Arc::clone(&config))
            else {
                continue;
            };
            let mut tls = rustls::StreamOwned::new(connection, stream);
            let mut request = String::new();
            let mut reader = BufReader::new(&mut tls);
            if reader.read_line(&mut request).is_err() {
                continue;
            }
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
                    break;
                }
            }
            let path = request.split_whitespace().nth(1).unwrap_or("").to_owned();
            let found = served.lock().unwrap().get(&path).cloned();
            let (status, body) = match found {
                Some(body) => ("200 OK", body),
                None => ("404 Not Found", b"missing".to_vec()),
            };
            let head = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = tls.write_all(head.as_bytes());
            let _ = tls.write_all(&body);
            tls.conn.send_close_notify();
            let _ = tls.flush();
        }
    });
    Releases { base, files, ca }
}

impl Releases {
    fn publish(&self, version: &str, manifest: &str, code: &[u8]) {
        let manifest = manifest.replace("version: 0.1.0", &format!("version: {version}"));
        let mut files = self.files.lock().unwrap();
        files.insert(
            format!("/probe/{version}/module.yml"),
            manifest.as_bytes().to_vec(),
        );
        files.insert(format!("/probe/{version}/module.wasm"), code.to_vec());
    }
}

fn ember_at(
    site: &Site,
    releases: &Releases,
    args: &[&str],
    input: &str,
) -> (bool, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ember"))
        .args(args)
        .current_dir(site.dir.path())
        .env("XDG_CACHE_HOME", site.cache.path())
        .env("SSL_CERT_FILE", releases.ca.path())
        .env("LANG", "C.UTF-8")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), input.as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn packages_from_a_source_are_pinned_fetched_and_checked() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - db.user:
        name: app
",
    );
    let releases = serve_releases();
    releases.publish("1.0.0", MYSQL_PACKAGE, probe_module());
    let id = std::fs::read_to_string(site.dir.path().join("ember.yml")).unwrap();
    let declare = |version: &str| {
        std::fs::write(
            site.dir.path().join("ember.yml"),
            format!(
                "{id}modules:\n  db: {{source: '{}/probe', version: {version}}}\n",
                releases.base
            ),
        )
        .unwrap();
    };
    declare("1.0.0");
    let check = || {
        ember_at(
            &site,
            &releases,
            &["-i", "hosts.yml", "check", "site.yml"],
            "",
        )
    };
    let update = |args: &[&str], answer: &str| {
        let mut all = vec!["update"];
        all.extend_from_slice(args);
        ember_at(&site, &releases, &all, answer)
    };

    let (ok, _, err) = check();
    assert!(!ok);
    assert!(err.contains("`modules.db` comes from a source, and ember.lock has no pin for it\n  hint: run `ember update`"), "{err}");

    let (ok, out, err) = update(&[], "y\n");
    assert!(ok, "{out}{err}");
    assert!(
        out.contains(&format!(
            "db: new, {}/probe@1.0.0\n  capabilities unchanged\n",
            releases.base
        )),
        "{out}"
    );
    assert!(out.contains("wrote ember.lock"), "{out}");
    let lock = std::fs::read_to_string(site.dir.path().join("ember.lock")).unwrap();
    assert!(
        lock.contains("  version: \"1.0.0\"\n  manifest: sha256:"),
        "{lock}"
    );
    let (ok, out, err) = check();
    assert!(ok, "{out}{err}");
    let (ok, out, _) = update(&[], "");
    assert!(ok);
    assert!(out.contains("ember.lock is up to date"), "{out}");

    std::fs::remove_dir_all(site.cache.path().join("ember/packages")).unwrap();
    releases.publish("1.0.0", MYSQL_PACKAGE, b"\0asm changed");
    let (ok, _, err) = check();
    assert!(!ok);
    assert!(
        err.contains("/probe/1.0.0/module.wasm` does not match ember.lock"),
        "{err}"
    );
    assert!(
        err.contains("`ember update db` pins the new files"),
        "{err}"
    );

    releases.publish("1.0.0", MYSQL_PACKAGE, probe_module());
    let wider = format!("{MYSQL_PACKAGE}    capabilities:\n      read: [/etc/extra]\n");
    releases.publish("1.1.0", &wider, probe_module());
    declare("1.1.0");
    let (ok, _, err) = check();
    assert!(!ok);
    assert!(err.contains("@1.1.0, but ember.lock pins"), "{err}");
    assert!(err.contains("hint: run `ember update db`"), "{err}");
    let (ok, out, err) = update(&["db"], "n\n");
    assert!(ok, "{out}{err}");
    assert!(out.contains("db: 1.0.0 → 1.1.0"), "{out}");
    assert!(out.contains("  + db.user may read /etc/extra\n"), "{out}");
    assert!(out.contains("ember.lock was left as it was"), "{out}");
    assert_eq!(
        std::fs::read_to_string(site.dir.path().join("ember.lock")).unwrap(),
        lock
    );
    let (ok, out, err) = update(&["db"], "y\n");
    assert!(ok, "{out}{err}");
    let (ok, out, err) = check();
    assert!(ok, "{out}{err}");
    let (ok, _, err) = update(&["web"], "");
    assert!(!ok);
    assert!(
        err.contains("`web` is not a package with a `source` in ember.yml"),
        "{err}"
    );

    releases.publish(
        "1.2.0",
        &MYSQL_PACKAGE.replace("version: 0.1.0", "version: 9.9.9"),
        probe_module(),
    );
    declare("1.2.0");
    let (ok, _, err) = update(&["db"], "y\n");
    assert!(!ok);
    assert!(
        err.contains("the package says it is version 9.9.9, but ember.yml asks for 1.2.0"),
        "{err}"
    );
}

#[test]
fn check_reports_missing_or_broken_module_code_once() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - db.user:
        name: a
    - db.user:
        name: b
",
    );
    with_package(&site, MYSQL_PACKAGE);
    let code = site.dir.path().join("packages/mysql/module.wasm");
    std::fs::remove_file(&code).unwrap();
    let (ok, _, err) = check_site(&site);
    assert!(!ok);
    assert_eq!(
        err.matches("cannot read the module code").count(),
        1,
        "{err}"
    );
    assert!(
        err.contains("error: packages/mysql/module.wasm: cannot read the module code"),
        "{err}"
    );
    assert!(
        err.contains("hint: build the package, so its module.wasm sits next to its module.yml"),
        "{err}"
    );

    std::fs::write(&code, b"\0asm broken").unwrap();
    let (ok, _, err) = check_site(&site);
    assert!(!ok);
    assert!(
        err.contains("error: packages/mysql/module.wasm: is not a valid module"),
        "{err}"
    );
}

#[test]
fn role_variables_reach_only_the_role_itself() {
    let site = Site::new(
        "- hosts: one
  roles:
    - role: greet
      vars:
        greeting: hello
  tasks:
    - import_role:
        name: greet
    - debug:
        msg: '{{ greeting | default(\"none\") }} {{ mark | default(\"none\") }}'
",
    );
    let root = site.dir.path();
    write(root, "roles/greet/defaults/main.yml", "greeting: hi\n");
    write(root, "roles/greet/vars/main.yml", "mark: '!'\n");
    write(
        root,
        "roles/greet/tasks/main.yml",
        "- copy:
    content: '{{ greeting }}{{ mark }}'
    dest: '{{ out }}/{{ greeting }}'
  notify: said
",
    );
    write(
        root,
        "roles/greet/handlers/main.yml",
        "- name: said
  debug:
    msg: 'handler {{ greeting }}{{ mark }}'
",
    );
    let (ok, out, err) = site.run_raw("site.yml", &[], None);
    assert!(ok, "{out}{err}");
    let out_dir = site.dir.path().join("out");
    assert_eq!(
        std::fs::read_to_string(out_dir.join("hello")).unwrap(),
        "hello!"
    );
    assert_eq!(std::fs::read_to_string(out_dir.join("hi")).unwrap(), "hi!");
    assert!(out.contains("\n    none none\n"), "{out}");
    assert!(out.contains("\n    handler hello!\n"), "{out}");
}

#[test]
fn check_refuses_a_locked_secret_on_a_command_line() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - command: 'login {{ token }}'
    - shell:
        cmd: 'login {{ token }}'
    - command:
        argv: [login, '{{ token }}']
",
    );
    write(
        site.dir.path(),
        "host_vars/one.yml",
        &format!("token: {}\n", site.encrypted("s3cret")),
    );
    let output = Command::new(env!("CARGO_BIN_EXE_ember"))
        .arg("-i")
        .arg(site.dir.path().join("hosts.yml"))
        .arg("check")
        .arg(site.dir.path().join("site.yml"))
        .output()
        .unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    assert!(!output.status.success(), "{err}");
    assert!(
        err.contains("site.yml:3:16: `cmd` contains a secret"),
        "{err}"
    );
    assert!(
        err.contains("site.yml:5:14: the script contains a secret"),
        "{err}"
    );
    assert!(
        err.contains("site.yml:7:15: `argv` contains a secret"),
        "{err}"
    );
    assert!(err.contains("3 problems found"), "{err}");
}

#[test]
fn lookups_read_files_render_templates_run_commands_and_keep_passwords() {
    let site = Site::new(
        "- hosts: one
  roles: [motd]
  tasks:
    - copy:
        content: \"{{ pipe('echo piped') }} {{ password('secrets/db.txt', length=12) }}\"
        dest: '{{ out }}/outside'
",
    );
    let root = site.dir.path();
    write(root, "roles/motd/files/banner.txt", "hello\n");
    write(
        root,
        "roles/motd/templates/part.j2",
        "for {{ inventory_hostname }}\n",
    );
    write(
        root,
        "roles/motd/tasks/main.yml",
        "- copy:
    content: \"{{ file('banner.txt') }} {{ template('part.j2') }}\"
    dest: '{{ out }}/motd'
",
    );
    let (ok, out, err) = site.run_raw("site.yml", &["--check"], None);
    assert!(ok, "{out}{err}");
    assert!(!root.join("secrets/db.txt").exists());
    let (ok, out, err) = site.run_raw("site.yml", &[], None);
    assert!(ok, "{out}{err}");
    let out_dir = root.join("out");
    assert_eq!(
        std::fs::read_to_string(out_dir.join("motd")).unwrap(),
        "hello for one\n"
    );
    let password = std::fs::read_to_string(root.join("secrets/db.txt")).unwrap();
    let password = password.trim_end();
    assert_eq!(password.len(), 12);
    assert!(
        password
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".,:-_".contains(c))
    );
    assert_eq!(
        std::fs::read_to_string(out_dir.join("outside")).unwrap(),
        format!("piped {password}")
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(root.join("secrets/db.txt"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let (ok, out, err) = site.run_raw("site.yml", &[], None);
    assert!(ok, "{out}{err}");
    assert!(out.contains("changed 0"), "{out}");
}

#[test]
fn lookup_calls_point_to_the_functions() {
    let site = Site::new(
        "- hosts: one
  tasks:
    - debug:
        msg: \"{{ lookup('file', 'x') }}\"
",
    );
    let (ok, out, err) = site.run_raw("site.yml", &["--check"], None);
    assert!(!ok, "{out}{err}");
    assert!(err.contains("lookups are functions: file('name')"), "{err}");
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn facts_list_services_and_packages() {
    let _systemd = SYSTEMD_LAB
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let lab = LabSite::on(
        "ember-systemd",
        "- hosts: lab
  become: true
  tasks:
    - facts.services:
      register: found
    - facts.packages:
      register: installed
    - assert:
        that:
          - found.services['ssh.service'].active == 'active'
          - found.services['ssh.service'].state == 'running'
          - found.services['ssh.service'].enabled == 'enabled'
          - installed.packages['openssh-server'].version is string
          - \"'ember-lab-missing' not in installed.packages\"
",
    );
    with_lab_package(&lab, "facts");
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(ok && out.contains("changed 0"), "{out}{err}");
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 0"), "{out}{err}");
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn ufw_rules_and_defaults_are_kept() {
    let _systemd = SYSTEMD_LAB
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let play = |state: &str| {
        format!(
            "- hosts: lab
  become: true
  tasks:
    - ufw.rule:
        port: '22'
        proto: tcp
        from: 10.0.0.0/8
        comment: office
        state: {state}
    - ufw.firewall:
        outgoing: deny
        logging: medium
"
        )
    };
    let reset = || {
        lab_ssh(
            "ember-systemd",
            "sudo ufw delete allow from 10.0.0.0/8 to any port 22 proto tcp >/dev/null; sudo ufw default allow outgoing >/dev/null; sudo ufw logging low >/dev/null",
        )
    };
    let lab = LabSite::on("ember-systemd", &play("present"));
    with_lab_package(&lab, "ufw");
    reset();
    let added = || lab_ssh("ember-systemd", "sudo ufw show added");
    let settings = || {
        lab_ssh(
            "ember-systemd",
            "grep -h '^DEFAULT_OUTPUT_POLICY\\|^LOGLEVEL' /etc/default/ufw /etc/ufw/ufw.conf",
        )
    };
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(ok && out.contains("changed 2"), "{out}{err}");
    assert!(!added().contains("10.0.0.0/8"), "{}", added());
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 2"), "{out}{err}");
    assert!(
        added().contains("ufw allow from 10.0.0.0/8 to any port 22 proto tcp comment 'office'"),
        "{}",
        added()
    );
    assert_eq!(
        settings(),
        "DEFAULT_OUTPUT_POLICY=\"DROP\"\nLOGLEVEL=medium\n"
    );
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 0"), "{out}{err}");
    write(lab.site.path(), "site.yml", &play("absent"));
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 1"), "{out}{err}");
    assert!(!added().contains("10.0.0.0/8"), "{}", added());
    reset();
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up, a musl agent and access to PyPI"]
fn pip_installs_into_a_virtualenv() {
    let _systemd = SYSTEMD_LAB
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let play = |state: &str| {
        format!(
            "- hosts: lab
  become: true
  tasks:
    - pip.virtualenv:
        path: /opt/ember-venv
      register: venv
    - pip.package:
        name: [six]
        python: '{{{{ venv.python }}}}'
        state: {state}
"
        )
    };
    let lab = LabSite::on("ember-systemd", &play("present"));
    with_lab_package(&lab, "pip");
    lab_ssh("ember-systemd", "sudo rm -rf /opt/ember-venv");
    let imports = || {
        lab_ssh(
            "ember-systemd",
            "/opt/ember-venv/bin/python -c 'import six; print(1)' 2>&1",
        )
    };
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(
        ok && out.contains("changed 1") && out.contains("unknown 1"),
        "{out}{err}"
    );
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 2"), "{out}{err}");
    assert_eq!(imports(), "1\n");
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(ok && out.contains("changed 0"), "{out}{err}");
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 0"), "{out}{err}");
    write(lab.site.path(), "site.yml", &play("absent"));
    let (ok, out, err) = lab.run(&[]);
    assert!(ok && out.contains("changed 1"), "{out}{err}");
    assert!(imports().contains("No module named"), "{}", imports());
    write(
        lab.site.path(),
        "site.yml",
        "- hosts: lab
  become: true
  tasks:
    - pip.package:
        name: [six]
",
    );
    let (ok, out, err) = lab.run(&[]);
    assert!(!ok && out.contains("break_system_packages"), "{out}{err}");
    lab_ssh("ember-systemd", "sudo rm -rf /opt/ember-venv");
}

struct Distro {
    container: &'static str,
    package: &'static str,
    reset: &'static str,
    old: &'static str,
    versions: [&'static str; 3],
}

fn lab_docker(container: &str, script: &str) -> String {
    let output = Command::new("docker")
        .args(["exec", container, "sh", "-c", script])
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn package_manager_works(distro: &Distro) -> LabSite {
    let [old, new, extra] = distro.versions;
    let package = distro.package;
    let play = |args: &str| format!("- hosts: lab\n  tasks:\n    - {package}.package:\n{args}");
    let lab = LabSite::on(
        "ember-target",
        &play("        name: [ember-probe, ember-extra]\n"),
    );
    write(
        lab.site.path(),
        "host_vars/lab.yml",
        &format!("connection: {{type: docker, host: {}}}\n", distro.container),
    );
    with_lab_package(&lab, package);
    with_lab_package(&lab, "facts");
    lab_docker(distro.container, distro.reset);
    let run = |flags: &[&str], changed: &str| {
        let (ok, out, err) = lab.run(flags);
        assert!(ok && out.contains(changed), "{out}{err}");
        out
    };
    let planned = run(&["--check", "--diff"], "changed 1");
    assert!(
        planned.contains(&format!("+ install `ember-probe` ({new})"))
            && planned.contains(&format!("+ install `ember-extra` ({extra})")),
        "{planned}"
    );
    run(&[], "changed 1");
    run(&[], "changed 0");
    write(
        lab.site.path(),
        "site.yml",
        &format!(
            "- hosts: lab\n  tasks:\n    - facts.packages:\n      register: found\n    - assert:\n        that:\n          - found.packages['ember-probe'].version == '{new}'\n"
        ),
    );
    run(&[], "failed 0");
    lab_docker(distro.container, distro.reset);
    lab_docker(distro.container, distro.old);
    write(
        lab.site.path(),
        "site.yml",
        &play("        name: [ember-probe]\n"),
    );
    run(&[], "changed 0");
    let upgrade = format!("~ upgrade `ember-probe` ({old} -> {new})");
    write(
        lab.site.path(),
        "site.yml",
        &play("        upgrade: true\n"),
    );
    let planned = run(&["--check", "--diff"], "changed 1");
    assert!(planned.contains(&upgrade), "{planned}");
    write(
        lab.site.path(),
        "site.yml",
        &play("        name: [ember-probe]\n        state: latest\n"),
    );
    let planned = run(&["--check", "--diff"], "changed 1");
    assert!(planned.contains(&upgrade), "{planned}");
    run(&[], "changed 1");
    run(&[], "changed 0");
    write(
        lab.site.path(),
        "site.yml",
        &play("        upgrade: true\n"),
    );
    run(&[], "changed 0");
    write(
        lab.site.path(),
        "site.yml",
        &play("        name: [ember-probe, ember-extra]\n        state: absent\n"),
    );
    let planned = run(&["--check", "--diff"], "changed 1");
    assert!(
        planned.contains(&format!("- remove `ember-probe` ({new})")),
        "{planned}"
    );
    run(&[], "changed 1");
    run(&[], "changed 0");
    write(
        lab.site.path(),
        "site.yml",
        &play("        name: [ember-nothing]\n"),
    );
    let (ok, out, err) = lab.run(&[]);
    assert!(!ok && out.contains("ember-nothing"), "{out}{err}");
    write(
        lab.site.path(),
        "site.yml",
        &play("        name: [ember-nothing]\n        update_cache: true\n        upgrade: true\n"),
    );
    let unknown = run(&["--check"], "unknown 1");
    assert!(
        unknown.contains("the package lists would be updated first"),
        "{unknown}"
    );
    lab
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn dnf_manages_packages_on_fedora_and_alma() {
    for container in ["ember-lab-fedora-1", "ember-lab-alma-1"] {
        let _ = package_manager_works(&Distro {
            container,
            package: "dnf",
            reset: "rpm -e --nodeps ember-probe ember-extra; true",
            old: "rpm -i --nosignature /srv/repo/ember-probe-1.0.rpm",
            versions: ["1.0-1", "2.0-1", "1.0-1"],
        });
    }
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn apk_manages_packages_on_alpine() {
    let _ = package_manager_works(&Distro {
        container: "ember-lab-alpine-1",
        package: "apk",
        reset: "apk del -q ember-probe ember-extra; true",
        old: "apk add -q ember-probe=1.0-r0 && sed -i 's/^ember-probe=.*/ember-probe/' /etc/apk/world",
        versions: ["1.0-r0", "2.0-r0", "1.0-r0"],
    });
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn pacman_manages_packages_on_arch() {
    let lab = package_manager_works(&Distro {
        container: "ember-lab-arch-1",
        package: "pacman",
        reset: "pacman -Rdd --noconfirm ember-probe ember-extra; true",
        old: "pacman -U --noconfirm /srv/repo/ember-probe-1.0-1-any.pkg.tar.zst",
        versions: ["1.0-1", "2.0-1", "1.0-1"],
    });
    write(
        lab.site.path(),
        "site.yml",
        "- hosts: lab\n  tasks:\n    - pacman.package:\n        name: [ember-probe]\n        update_cache: true\n",
    );
    let (ok, out, err) = lab.run(&["--check"]);
    assert!(
        !ok && err
            .contains("`update_cache` without `upgrade` would leave the host partly upgraded"),
        "{out}{err}"
    );
}

#[test]
#[ignore = "needs the lab: lab/lab.sh up and a musl agent"]
fn become_works_with_doas_and_in_a_container_with_su() {
    let _systemd = SYSTEMD_LAB
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let play = "- hosts: lab
  tasks:
    - command: id -un
      register: me
    - command: id -un
      become: true
      register: root
    - command: id -un
      become: true
      become_user: nobody
      register: nobody
    - command: id -un
      become: true
      become_method: sudo
      register: sudo
    - assert:
        that:
          - root.stdout == 'root'
          - nobody.stdout == 'nobody'
          - sudo.stdout == 'root'
";
    let lab = LabSite::on("ember-systemd", play);
    let config = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../lab/.state/ssh_config")
        .canonicalize()
        .unwrap();
    write(
        lab.site.path(),
        "host_vars/lab.yml",
        &format!(
            "connection:\n  host: ember-systemd\n  become: doas\n  ssh_options: [-F, '{}']\n",
            config.display()
        ),
    );
    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
    write(
        lab.site.path(),
        "host_vars/lab.yml",
        "connection: {type: docker, host: ember-lab-systemd-1, become: su}\n",
    );
    let (ok, out, err) = lab.run(&[]);
    assert!(ok, "{out}{err}");
    write(
        lab.site.path(),
        "host_vars/lab.yml",
        "connection: {type: docker, host: ember-lab-systemd-1, user: ops, become: su}\n",
    );
    let (ok, out, err) = lab.run(&[]);
    assert!(
        !ok && out.contains("su can become `root` only when the connection's user is root"),
        "{out}{err}"
    );
}
