# Writing packages

A package is a Rust crate built for `wasm32-wasip2` with Ember's SDK, plus a
`module.yml` that declares its modules. The packages in `modules/` of the
Ember repository are built this way; this page uses
[`cron`](packages/cron.md) as the example. How a project uses a package is
described in [Packages](concepts/packages.md).

## Layout

```text
modules/
├── Cargo.toml        # the workspace: every package and the SDK
├── build.sh
├── sdk/              # the ember-module crate
└── cron/
    ├── Cargo.toml
    ├── module.yml    # package, modules, arguments, results, capabilities
    ├── README.md     # the package's page; tables filled from module.yml
    └── src/
        ├── lib.rs
        └── table.rs
```

`module.wasm` is written next to `module.yml` by the build and is not
committed. The crate's name must be the directory's name, since the build
copies `<name>.wasm`:

```toml
# modules/cron/Cargo.toml
[package]
name = "cron"
version.workspace = true
edition.workspace = true
license.workspace = true
publish.workspace = true

[lib]
crate-type = ["cdylib", "rlib"]

[dependencies]
ember-module.workspace = true
serde = { version = "1", features = ["derive"] }

[lints]
workspace = true
```

`cdylib` is the WebAssembly component; `rlib` lets `cargo test` build the
crate for the machine you test on. A new package is added to `members` in
`modules/Cargo.toml`. The SDK is not published to crates.io; packages use it
from `modules/sdk`.

## module.yml

```yaml
package: cron
version: 0.1.0
interface: 1
description: cron jobs and variables
modules:
  job:
    description: Adds, updates or removes a job in a crontab or a cron file.
    args:
      name: {type: str, description: "marks the job, as `#Ember: <name>` on the line above it"}
      job: {type: str, optional: true, description: the command; required when present}
      special_time: {type: enum, values: [reboot, yearly, annually, monthly, weekly, daily, hourly], optional: true, description: instead of the five fields}
      cron_file: {type: str, optional: true, description: "a file name in `/etc/cron.d` instead of a crontab"}
      disabled: {type: bool, default: false, description: keep the job commented out}
      state: {type: enum, values: [present, absent], default: present, description: whether the job exists}
      # ...
    result:
      line: {type: str, description: the line as written}
    capabilities:
      read: [/etc/cron.d/*]
      write: [/etc/cron.d/*]
      run: [crontab]
      run_while_checking: [crontab -l]
```

| Key | |
|---|---|
| `package` | the package's name: lowercase letters, digits and `_`, starting with a letter |
| `version` | `major.minor.patch`, such as `0.1.0` |
| `interface` | the module interface the code is built for; this Ember supports `1` |
| `description` | one line for the package list |
| `modules` | the modules, by name; at least one |

Each module takes `description`, `args`, `result` and `capabilities`, all
optional. A module name follows the same rules as the package name.

### Arguments

An argument is a type, or a map with `type` and settings. `name: str` is
short for `name: {type: str}`, a required text argument.

| Type | Accepts |
|---|---|
| `str` | text; numbers and booleans are refused, so values like `'30'` are quoted |
| `int` | a whole number |
| `float` | a number |
| `bool` | `true` or `false` |
| `path` | an absolute path |
| `any` | any value |
| `enum` | one of `values`, a list of text |
| `list` | a list; `of` gives the type of its items |
| `map` | a map; `of` gives the type of its values, or `fields` declares known keys |

| Setting | |
|---|---|
| `default` | the value when the argument is left out; checked against the type |
| `optional` | `true`: the argument may be left out, and is then absent |
| `secret` | `true`: the value is shown as `<secret>` in output |
| `description` | a line for the README table |
| `of`, `values`, `fields` | as in the type table |

An argument without `default` or `optional: true` is required. `default` and
`optional` do not go together. A `null` value counts as left out. The types
inside `of` take only a type; `fields` take full argument specs:

```yaml
# from the docker package
services: {type: list, of: str, optional: true, description: only these services; all when left out}
```

```yaml
args:
  users:
    type: list
    of: {type: map, fields: {name: str, shell: {type: str, default: /bin/sh}}}
```

`ember check` applies these rules to every task, so a module receives only
arguments that fit, with defaults filled in.

### Result

`result` declares the fields a module returns, each with a type and a
description. A task that registers the result can use these fields and the
ones every task has; anything else is an error before the run. The names
`changed`, `failed`, `skipped`, `skip_reason`, `msg`, `attempts` and
`results` belong to Ember and cannot be result fields.

### Capabilities

Each module lists what it may do on a host; the agent refuses everything
else. The meaning of each key is described under
[Capabilities](concepts/packages.md#capabilities). Each key takes a list of
text:

| Key | Each entry |
|---|---|
| `read`, `write`, `api` | an absolute path, or one that starts with an argument of type `path`; `*` and `**` match |
| `connect` | `host:port` or a socket path; the port is digits or an `int` argument after `:` |
| `run`, `run_while_checking` | a command; its words, split at spaces, must start the command run |

`{name}` puts the task's argument `name` into an entry. It must be a `str`,
`int`, `path` or `enum` argument that is required or has a default:

```yaml
# from the docker package
capabilities:
  read: ["{project_src}/*"]
  run: [docker compose]
  run_while_checking:
    - "docker compose --project-directory {project_src} config"
    - "docker compose --project-directory {project_src} ps"
```

Ask for as little as the module needs: users see every capability when they
pin the package, and every change to them when they update it.

## The SDK

The `ember-module` crate (`ember_module` in code) connects a type that
implements `Package` to Ember:

```rust
use ember_module::{Effect, Error, Outcome, Package, Problem, Result, Text, Value, from_value};
use serde::Deserialize;

#[derive(Deserialize)]
struct Env {
    name: String,
    value: Option<String>,
    user: Option<String>,
    cron_file: Option<String>,
    state: State,
}

struct Cron;

impl Package for Cron {
    fn validate(module: &str, args: &Value) -> Vec<Problem> {
        match module {
            "job" => validate_job(args),
            "env" => validate_env(args),
            _ => Vec::new(),
        }
    }

    fn run(module: &str, args: &Value, check: bool) -> Result<Outcome> {
        match module {
            "env" => {
                let env: Env = from_value(args)?;
                // read the table, change it unless `check`, describe the change
            }
            // ...
            other => Err(Error::failed(format!("the cron package has no module `{other}`"))),
        }
    }
}

ember_module::package!(Cron);
```

`module` is the name without the namespace, such as `job`. `from_value`
reads the arguments into a type with `serde::Deserialize`; an optional
argument that was left out is absent, so it fits an `Option` field.

### validate

`validate` runs during `ember check`, on the controller, for every task whose
arguments are known before the run. It has no access to the host and must
finish within about three seconds. Each `Problem` names the argument it is
about, so the error points at that line of the playbook; a dotted path such
as `users.0.name` points further in:

```rust
problems.push(
    Problem::new("cron_file", "`cron_file` is a file name in /etc/cron.d")
        .hint("use only letters, digits, `_` and `-`; cron skips names with dots"),
);
```

`validate` is not called for arguments that depend on values known only at
run time, nor again when the task runs, so `run` must still refuse
arguments it cannot use.

### run

`run` does the work and returns an `Outcome`:

| | |
|---|---|
| `Outcome::unchanged()` | nothing to do |
| `.change(effect, verb, text)` | one change; any change makes the task changed. `effect` is `Effect::Add`, `Update` or `Remove` |
| `.with(key, value)` | a result field |
| `Outcome::skipped(text)` | the task is skipped, with the reason |
| `Outcome::unknown(text)` | the outcome cannot be known yet, with the reason |

`Text` builds the line shown for a change from parts that are styled apart:
`plain`, `name`, `path` and `detail`. From cron:

```rust
let text = Text::new()
    .plain("the job ")
    .name(&job.name)
    .plain(" to ")
    .path(table.shown());
Ok(Outcome::unchanged()
    .change(Effect::Add, "add", text)
    .with("line", line.unwrap_or_default()))
```

`Error::failed(message)` fails the task. `Error::unknown(reason)` reports
it as unknown, which is what check mode does when the answer depends on a
change an earlier task would make. The host functions return the same
errors, so `?` passes them on.

### Host functions

| Function | |
|---|---|
| `read(path)` | the content of a file, `None` when it does not exist |
| `stat(path)` | a `FileInfo` (kind, mode, uid, gid, size, link target), `None` when missing |
| `write(path, content, mode)` | write a file, with a mode such as `Some(0o644)` |
| `remove(path)` | remove a file; `true` when it existed |
| `run(argv, stdin)` | run a command without a shell; an `Output` with `code`, `stdout`, `stderr` |
| `api(socket, method, path, headers, body)` | one HTTP request over a Unix socket; a `Response` with `status`, `headers`, `body` |
| `connect(address)` | a `Connection` to `host:port` or a socket path, with `std::io::Read` and `Write` |
| `kept(key, open, work)` | keep a value, such as a connection, for the next tasks on the same host; dropped when `work` fails |

Paths are absolute, without `.` or `..` parts. Each call must be covered by
the module's capabilities for the task's arguments.

### Check mode

When `check` is true, `run` reports what it would change without changing
it. The host also holds the module to that: writes and removals are kept in
memory, so later tasks of the run see them while the host stays as it was;
commands run only when `run_while_checking` covers them; `api` sends only
`GET` and `HEAD`. Connections are not limited in check mode, so a module
that uses `connect` must not send changes when `check` is true.

A command whose program does not exist yet fails with an unknown error in
check mode, which the run shows as unknown: a task earlier in the run, such
as `apt` or `pip.virtualenv`, may install it.

## Building

```sh
modules/build.sh
```

`build.sh` builds every package of the workspace for `wasm32-wasip2` and
copies each to `<package>/module.wasm`. The toolchain is pinned in
`modules/rust-toolchain.toml`, with the target; rustup installs both.

## Documenting

`README.md` is written by hand, and Ember fills its tables from
`module.yml`. Each table goes between a marker and `<!-- /ember -->`:

```markdown
## cron.job

<!-- ember:args job -->
<!-- /ember -->

<!-- ember:result job -->
<!-- /ember -->

## Capabilities

<!-- ember:capabilities -->
<!-- /ember -->
```

| Marker | Table |
|---|---|
| `<!-- ember:args <module> -->` | the module's arguments; required for every module |
| `<!-- ember:result <module> -->` | the module's result fields |
| `<!-- ember:capabilities <module> -->` | the module's capabilities |
| `<!-- ember:capabilities -->` | the capabilities of all modules together |

```sh
ember package docs modules/cron           # fill the tables
ember package docs --check modules/cron   # fail when README.md is out of date
```

For `ember package docs`, the package and every module, argument and result
field need a `description`. In the Ember repository the README becomes the
package's page on this site, and the tests fail when a README is out of
date.

## Testing

`cargo test` in `modules/` runs each package's unit tests on the machine
you test on. The host functions answer only inside Ember, so tests cover the
parts that do not call them; cron tests how it builds lines and finds jobs
by their marker.

To try a package on hosts, declare it with `path` in a project:

```yaml
# ember.yml
modules:
  cron: {path: packages/cron}
```

The directory needs `module.yml` and the built `module.wasm`. Then
`ember check` checks the tasks and runs `validate`, `ember run --check
--diff` shows what would change, and `ember run` applies it. Hosts need the
`ember-agent-wasm-<arch>` agent.

Continuous integration runs `cargo fmt --check`, `cargo clippy` for
`wasm32-wasip2`, `cargo test` and `build.sh` in `modules/`.

## Releasing

A package in the Ember repository is released by a tag
`<package>-v<version>`, such as `cron-v0.1.0`:

1. Raise `version` in `module.yml`; that version is the package's, not the
   one in `Cargo.toml`.
2. Merge to `main`.
3. Tag the commit on `main` and push the tag.

The `package` workflow runs the checks, refuses a tag that is not on `main`
or does not match a package and its `module.yml` version, builds the package
and publishes a GitHub release with `module.yml`, `module.wasm` and
`SHA256SUMS`, with build provenance attested. Projects then take it with:

```yaml
modules:
  cron: {source: github.com/ember-cm/ember/cron, version: 0.1.0}
```

A package kept in its own repository is declared as
`github.com/<owner>/<repo>` and fetched from its GitHub release
`v<version>`. Any other `https://` source is fetched from
`<source>/<version>/module.yml` and `<source>/<version>/module.wasm`.
