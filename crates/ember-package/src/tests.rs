use ember_model::{Node, Shape, Tag, Value};

use crate::{
    CODE, Declared, Kind, Lock, Locked, Package, Packages, Piece, Remote, declarations, grants,
    manifest,
};

const MYSQL: &str = r#"
package: mysql
version: 0.1.0
interface: 1
modules:
  user:
    args:
      name: str
      host: {type: str, default: localhost}
      password: {type: str, secret: true, optional: true}
      priv: {type: map, of: str, optional: true}
      state: {type: enum, values: [present, absent], default: present}
      login_unix_socket: {type: path, default: /run/mysqld/mysqld.sock}
      login_port: {type: int, default: 3306}
      grants: {type: list, of: {type: map, fields: {target: str, what: {type: list, of: str}}}, optional: true}
    result:
      user: str
      roles: {type: list, of: str}
    capabilities:
      connect: ["{login_unix_socket}", "127.0.0.1:{login_port}"]
      read: [/etc/mysql/**]
  db:
    args:
      name: str
"#;

fn yaml(text: &str) -> Node {
    ember_yaml::load(text, "module.yml").unwrap()
}

fn error(text: &str) -> String {
    manifest(&yaml(text))
        .unwrap_err()
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

fn with_user(args: &str) -> String {
    format!("package: p\nversion: 1.0.0\ninterface: 1\nmodules:\n  m:\n    args:\n{args}")
}

#[test]
fn reads_a_manifest_with_types_results_and_capabilities() {
    let found = manifest(&yaml(MYSQL)).unwrap();
    assert_eq!(found.package, "mysql");
    let user = &found.modules["user"];
    assert_eq!(user.args.len(), 8);
    assert_eq!(
        user.shape(),
        vec![
            ("user".to_owned(), Shape::Unknown),
            ("roles".to_owned(), Shape::List(Box::new(Shape::Unknown))),
        ]
    );
    assert_eq!(
        user.capabilities.connect[0].pieces,
        vec![Piece::Arg("login_unix_socket".to_owned())]
    );
    assert_eq!(
        user.capabilities.connect[1].pieces,
        vec![
            Piece::Text("127.0.0.1:".to_owned()),
            Piece::Arg("login_port".to_owned())
        ]
    );
    assert!(matches!(&user.args[7].1.kind, Kind::List(item) if matches!(**item, Kind::Fields(_))));
}

#[test]
fn checks_task_arguments_and_fills_in_defaults() {
    let found = manifest(&yaml(MYSQL)).unwrap();
    let user = &found.modules["user"];
    let check = |args: &str| user.check("mysql.user", &yaml(args));
    let checked = check("{name: app, password: hunter2}").unwrap();
    let Value::Map(entries) = checked.value else {
        panic!("not a map")
    };
    assert_eq!(entries["host"].value, Value::Str("localhost".to_owned()));
    assert_eq!(entries["state"].value, Value::Str("present".to_owned()));
    assert_eq!(entries["password"].tag, Some(Tag::Secret));
    assert!(!entries.contains_key("priv"));

    let message = |args: &str| check(args).unwrap_err().to_string();
    assert!(message("{host: x}").contains("`mysql.user` needs `name`"));
    assert!(
        message("{name: a, nmae: b}")
            .contains("has no argument `nmae`\n  hint: did you mean `name`?")
    );
    assert!(message("{name: 1}").contains("`name` must be text\n  hint: quote it"));
    assert!(
        message("{name: a, state: presnt}")
            .contains("must be one of present, absent\n  hint: did you mean `present`?")
    );
    assert!(
        message("{name: a, login_port: '3306'}")
            .contains("must be a whole number\n  hint: remove the quotes")
    );
    assert!(message("{name: a, login_unix_socket: run/x}").contains("must be an absolute path"));
    assert!(message("{name: a, priv: {db: 1}}").contains("`priv.db` must be text"));
    assert!(
        message("{name: a, grants: [{target: x, wat: []}]}")
            .contains("`grants[0]` has no field `wat`\n  hint: did you mean `what`?")
    );
    assert!(message("{name: a, grants: [{what: [x]}]}").contains("`grants[0]` needs `target`"));
    assert!(message("[name]").contains("`mysql.user` needs a map of arguments"));
    assert!(
        found.modules["db"]
            .check("mysql.db", &yaml("{name: x}"))
            .is_ok()
    );
}

#[test]
fn explains_mistakes_in_manifests() {
    assert!(
        error(&with_user("      a: bol\n"))
            .contains("unknown type `bol`\n  hint: did you mean `bool`?")
    );
    assert!(
        error(&with_user("      a: list\n"))
            .contains("`list` needs the long form, such as `{type: list, of: str}`")
    );
    assert!(
        error(&with_user("      a: {type: int, default: x}\n"))
            .contains("`modules.m.args.a.default` must be a whole number")
    );
    assert!(
        error(&with_user(
            "      a: {type: str, default: x, optional: true}\n"
        ))
        .contains("has a `default`, so it is optional already")
    );
    assert!(
        error(&with_user(
            "      a: {type: list, of: {type: str, default: x}}\n"
        ))
        .contains("takes only a type")
    );
    assert!(
        error(&with_user("      a: {type: str, values: [x]}\n"))
            .contains("`values` does not apply to type `str`")
    );
    assert!(
        error(&with_user("      a: {type: enum, values: [x, x]}\n"))
            .contains("`x` is listed twice")
    );
    assert!(
        error(&with_user("      a: {typ: str}\n"))
            .contains("has no setting `typ`\n  hint: did you mean `type`?")
    );
    assert!(error(&with_user("      A: str\n")).contains("`A` is not valid as an argument name"));
    assert!(
        error("package: p\nversion: '1.0'\ninterface: 1\nmodules: {m: {}}\n")
            .contains("`version` must look like `1.2.3`")
    );
    assert!(
        error("package: p\nversion: 1.0\ninterface: 1\nmodules: {m: {}}\n")
            .contains("`version` must be text\n  hint: quote it")
    );
    assert!(
        error("package: p\nversion: 1.0.0\ninterface: 2\nmodules: {m: {}}\n")
            .contains("needs interface 2, and this Ember supports interface 1")
    );
    assert!(
        error(
            "package: p\nversion: 1.0.0\ninterface: 1\nmodules: {m: {result: {changed: bool}}}\n"
        )
        .contains("`changed` is set by Ember")
    );
    assert!(
        error("package: p\nversion: 1.0.0\ninterface: 1\nmodules: {}\n")
            .contains("`modules` must not be empty")
    );
}

#[test]
fn capabilities_refer_only_to_complete_scalar_arguments() {
    let caps =
        |args: &str, caps: &str| error(&format!("{}    capabilities:\n{caps}", with_user(args)));
    assert!(caps("      dir: path\n", "      read: [\"{dirr}/x\"]\n").contains("`{dirr}` in `modules.m.capabilities.read` is not an argument of this module\n  hint: did you mean `dir`?"));
    assert!(
        caps(
            "      dir: {type: path, optional: true}\n",
            "      read: [\"{dir}\"]\n"
        )
        .contains("refers to an optional argument\n  hint: give `dir` a default")
    );
    assert!(
        caps(
            "      dirs: {type: list, of: path}\n",
            "      read: [\"{dirs}\"]\n"
        )
        .contains("must be an argument of type str, int, path or enum")
    );
    assert!(
        caps("      dir: str\n", "      read: [\"{dir}/x\"]\n")
            .contains("must be an absolute path")
    );
    assert!(caps("      a: str\n", "      read: [etc/x]\n").contains("must be an absolute path"));
    assert!(
        caps(
            "      port: str\n",
            "      connect: [\"localhost:{port}\"]\n"
        )
        .contains("must be `host:port` or a socket path")
    );
    assert!(
        caps("      a: str\n", "      connect: [localhost]\n")
            .contains("must be `host:port` or a socket path")
    );
    assert!(
        caps("      a: str\n", "      run: [\"docker {b}\"]\n")
            .contains("`{b}` in `modules.m.capabilities.run` is not an argument")
    );
    assert!(caps("      a: str\n", "      exec: [x]\n").contains("has no setting `exec`"));
    let ok = format!(
        "{}    capabilities:\n      run: [docker compose]\n      run_while_checking: [docker compose ps]\n      api: [/var/run/docker.sock]\n      connect: [\"db.local:5432\"]\n",
        with_user("      a: str\n")
    );
    let found = manifest(&yaml(&ok)).unwrap();
    let caps = &found.modules["m"].capabilities;
    assert_eq!(caps.run.len(), 1);
    assert_eq!(caps.run.first().map(Vec::len), Some(2));
    assert_eq!(caps.run_while_checking.first().map(Vec::len), Some(3));
}

#[test]
fn projects_list_packages_by_namespace() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("modules/mysql")).unwrap();
    std::fs::write(root.path().join("modules/mysql/module.yml"), MYSQL).unwrap();
    let settings = |text: &str| -> Result<Packages, Vec<ember_model::Error>> {
        let mut packages = Packages::default();
        for declaration in declarations(&yaml(text))? {
            if let Declared::Path(dir) = &declaration.declared {
                packages.insert(declaration.namespace, Package::local(root.path(), dir)?);
            }
        }
        Ok(packages)
    };
    let packages = settings("{db: {path: modules/mysql}}").unwrap();
    let origin = yaml("x").origin;
    assert_eq!(
        packages.resolve("db.user", &origin).unwrap().module.name,
        "user"
    );
    let message = |name: &str| packages.resolve(name, &origin).unwrap_err().to_string();
    assert!(
        message("dv.user")
            .contains("no package is set up as `dv`\n  hint: did you mean `db.user`?")
    );
    assert!(message("docker.compose").contains(
        "hint: add it to ember.yml, for example `modules: {docker: {path: modules/docker}}`"
    ));
    assert!(message("db.usr").contains(
        "package `mysql` (modules/mysql) has no module `usr`\n  hint: did you mean `db.user`?"
    ));

    let errors = |text: &str| {
        settings(text)
            .unwrap_err()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert!(
        errors("{db: {source: github.com/x/y, version: '1'}}")
            .contains("must be an exact version such as `0.1.2`, not `1`")
    );
    assert!(
        errors("{db: {source: github.com/x/y, version: 1.0.0-rc.1}}")
            .contains("must be an exact version such as `0.1.2`, not `1.0.0-rc.1`")
    );
    assert!(errors("{db: {source: github.com/x/y}}").contains("needs an exact `version`"));
    assert!(
        errors("{db: {source: github.com/x, version: 0.1.0}}")
            .contains("must be `github.com/<owner>/<repo>`, `github.com/<owner>/<repo>/<package>`")
    );
    assert!(
        errors("{db: {source: github.com/a/b/c/d, version: 0.1.0}}")
            .contains("must be `github.com/<owner>/<repo>`")
    );
    assert!(
        errors("{db: {source: 'http://x/y', version: 0.1.0}}").contains("or an `https://` address")
    );
    assert!(
        errors("{db: {path: x, source: github.com/x/y, version: 0.1.0}}")
            .contains("either `path` or `source`")
    );
    assert!(errors("{db: {version: 0.1.0}}").contains("`version` only applies to `source`"));
    for outside in ["/abs", "../shared/db", "modules/../../db"] {
        assert!(
            errors(&format!("{{db: {{path: '{outside}'}}}}")).contains(&format!(
                "must be a directory inside the project, not `{outside}`"
            )),
            "{outside}"
        );
    }
    assert!(
        errors("{db: {path: modules/none}}")
            .contains("modules/none/module.yml:0:0: cannot read the package manifest")
    );
    assert!(
        errors("{Db: {path: modules/mysql}}").contains("`Db` is not valid as a namespace name")
    );
    assert!(errors("[x]").contains("`modules` must be a map of namespaces to packages"));
}

#[test]
fn grants_fill_in_the_checked_arguments() {
    let found = manifest(&yaml(MYSQL)).unwrap();
    let user = &found.modules["user"];
    let checked = user
        .check("mysql.user", &yaml("{name: app, login_port: 3307}"))
        .unwrap();
    let grants = user.capabilities.grant(&checked).unwrap();
    assert_eq!(
        grants.connect,
        vec![
            "/run/mysqld/mysqld.sock".to_owned(),
            "127.0.0.1:3307".to_owned()
        ]
    );
    assert_eq!(grants.read, vec!["/etc/mysql/**".to_owned()]);
    let widened = user
        .check(
            "mysql.user",
            &yaml("{name: app, login_unix_socket: '/run/*'}"),
        )
        .unwrap();
    assert_eq!(
        user.capabilities.grant(&widened).unwrap_err(),
        "`login_unix_socket` is `/run/*`, which cannot be part of the module's capabilities"
    );
}

#[test]
fn run_prefixes_fill_in_the_checked_arguments() {
    let found = manifest(&yaml(
        "package: docker
version: 0.1.0
interface: 1
modules:
  compose:
    args:
      project_src: path
    capabilities:
      run: [docker compose]
      run_while_checking: [\"docker compose --project-directory {project_src} ps\"]
",
    ))
    .unwrap();
    let compose = &found.modules["compose"];
    let checked = compose
        .check("docker.compose", &yaml("{project_src: /srv/my app}"))
        .unwrap();
    let grants = compose.capabilities.grant(&checked).unwrap();
    assert_eq!(
        grants.run,
        vec![vec!["docker".to_owned(), "compose".to_owned()]]
    );
    assert_eq!(
        grants.run_while_checking,
        vec![
            [
                "docker",
                "compose",
                "--project-directory",
                "/srv/my app",
                "ps"
            ]
            .map(str::to_owned)
            .to_vec()
        ]
    );
}

#[test]
fn sources_name_their_release_files() {
    let declared = declarations(&yaml(
        "{a: {source: github.com/ember-org/mysql, version: 0.1.2}, b: {source: 'https://example.org/pkg/', version: 1.0.0}, c: {source: github.com/ember-cm/ember/mysql, version: 0.1.0}}",
    ))
    .unwrap();
    let urls: Vec<String> = declared
        .iter()
        .map(|declaration| match &declaration.declared {
            Declared::Remote(remote) => remote.url(CODE),
            Declared::Path(_) => String::new(),
        })
        .collect();
    assert_eq!(
        urls,
        vec![
            "https://github.com/ember-org/mysql/releases/download/v0.1.2/module.wasm",
            "https://example.org/pkg/1.0.0/module.wasm",
            "https://github.com/ember-cm/ember/releases/download/mysql-v0.1.0/module.wasm",
        ]
    );
}

#[test]
fn locks_survive_a_round_trip_and_refuse_damage() {
    let hash = "ab".repeat(32);
    let mut lock = Lock::default();
    lock.packages.insert(
        "db".to_owned(),
        Locked {
            remote: Remote {
                source: "github.com/x/y".to_owned(),
                version: "0.1.2".to_owned(),
            },
            manifest: hash.clone(),
            code: hash.clone(),
        },
    );
    let text = lock.text();
    assert!(text.contains(&format!("  code: sha256:{hash}\n")), "{text}");
    assert_eq!(Lock::parse(&yaml(&text)).unwrap(), lock);
    let damaged = text.replace("code: sha256:", "code: md5:");
    assert!(
        Lock::parse(&yaml(&damaged))
            .unwrap_err()
            .to_string()
            .contains("ember.lock is damaged: `db.code` must be a sha256")
    );
}

#[test]
fn grants_are_listed_per_module() {
    let found = manifest(&yaml(MYSQL)).unwrap();
    let grants: Vec<String> = grants(&found)
        .into_iter()
        .map(|(module, grant)| format!("{module}: {grant}"))
        .collect();
    assert!(
        grants
            .iter()
            .any(|grant| grant.starts_with("user: connect ")),
        "{grants:?}"
    );
}

#[test]
fn readmes_get_their_tables_from_the_manifest() {
    let found = manifest(&yaml(
        r#"
package: probe
version: 1.0.0
interface: 1
description: a probe
modules:
  file:
    description: Writes a file.
    args:
      path: {type: path, description: "the file | target"}
      mode: {type: enum, values: [a, b], default: a, description: the mode}
      token: {type: str, secret: true, optional: true, description: a token}
    result:
      size: {type: int, description: the size}
    capabilities:
      write: ["{path}"]
      run: [probe ls]
"#,
    ))
    .unwrap();
    assert!(crate::docs::missing(&found).is_empty());
    let readme = "# probe\n\n<!-- ember:args file -->\nold\n<!-- /ember -->\n\n<!-- ember:result file -->\n<!-- /ember -->\n\n<!-- ember:capabilities -->\n<!-- /ember -->\n";
    let updated = crate::docs::update(readme, &found).unwrap();
    assert_eq!(
        updated,
        "# probe\n\n<!-- ember:args file -->\n| Argument | Type | Default | |\n|---|---|---|---|\n| `path` | path | required | the file \\| target |\n| `mode` | `a`, `b` | `a` | the mode |\n| `token` | text, secret |  | a token |\n<!-- /ember -->\n\n<!-- ember:result file -->\n| Field | Type | |\n|---|---|---|\n| `size` | int | the size |\n<!-- /ember -->\n\n<!-- ember:capabilities -->\n| | |\n|---|---|\n| write | `{path}` |\n| run | `probe ls` |\n<!-- /ember -->\n"
    );
    assert_eq!(crate::docs::update(&updated, &found).unwrap(), updated);
    for (readme, message) in [
        ("# probe\n", "has no arguments of `file`"),
        (
            "<!-- ember:args file -->\n",
            "has no `<!-- /ember -->` after it",
        ),
        (
            "<!-- ember:args nope -->\n<!-- /ember -->\n",
            "names module `nope`, which is not declared",
        ),
        (
            "<!-- ember:table -->\n<!-- /ember -->\n",
            "not a section Ember knows",
        ),
    ] {
        let error = crate::docs::update(readme, &found).unwrap_err();
        assert!(error.contains(message), "{error}");
    }
    let bare = manifest(&yaml(MYSQL)).unwrap();
    let missing = crate::docs::missing(&bare);
    assert!(missing.contains(&"the package".to_owned()));
    assert!(missing.contains(&"argument `host` of `user`".to_owned()));
    assert!(missing.contains(&"result field `roles` of `user`".to_owned()));
}
