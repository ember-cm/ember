# Packages

Modules that Ember does not include come in packages. A package is
WebAssembly code, `module.wasm`, and a manifest, `module.yml`, that declares
each module's arguments, its result and what it may do on a host. The
packages that come from the Ember repository are listed under
[Packages](../packages/index.md); [Writing packages](../writing-packages.md)
covers making one.

## Declaring packages

A project takes packages in the `modules:` section of
[`ember.yml`](projects.md). Each entry names a namespace and where the
package comes from:

```yaml
# ember.yml
id: ...
modules:
  cron: {source: github.com/ember-cm/ember/cron, version: 0.1.0}
  app: {path: packages/app}
```

| Key | |
|---|---|
| `source` | where released packages are fetched from; needs `version` |
| `version` | the exact version, such as `0.1.0`; no ranges |
| `path` | a directory with `module.yml` and `module.wasm`, inside the project, relative to its root |

An entry takes either `path` or `source` with `version`, not both. A
namespace, like a package or module name, uses lowercase letters, digits and
`_`, and starts with a letter. The namespace is yours to choose: `db: {path:
packages/mysql}` makes the modules of the `mysql` package `db.user` and
`db.db`.

A `source` takes one of three forms, and Ember fetches `module.yml` and
`module.wasm` from these addresses:

| `source` | Files fetched from |
|---|---|
| `github.com/<owner>/<repo>/<package>` | the GitHub release `<package>-v<version>` of the repository |
| `github.com/<owner>/<repo>` | the GitHub release `v<version>` |
| `https://example.org/packages/app` | `https://example.org/packages/app/<version>/` |

A local package (`path`) is read as it is on every check and run, so its
`module.wasm` must be built first. A package from a source must be pinned in
`ember.lock` before it can be used.

## Using modules

A package module is named `<namespace>.<module>`:

```yaml
- cron.job:
    name: backup
    minute: '30'
    hour: '2'
    job: /usr/local/bin/backup
  register: backup
```

`ember check` checks every use against the manifest: unknown arguments,
missing required ones, wrong types and values outside an `enum` are errors,
with a hint when a name is close. The package may check the arguments
further; that code runs on the controller with no access to files, commands
or the network. Arguments that depend on values known only at run time,
such as registered results, are checked when the task runs.

A registered result has the fields of the module's `result` and the fields
every task has (`changed`, `failed`, `skipped`, `skip_reason`, `msg`). Using
any other field, such as `backup.lin`, is an error before the run.

Package modules run in the agent on the host. Hosts that run one need the
agent build with the module runtime, `ember-agent-wasm-<arch>`, next to
`ember` or in `EMBER_AGENT_DIR`. Ember compiles the module for the host's
architecture on the controller, caches it, and uploads it the first time a
host needs it. Package modules do not run on localhost yet.

## `ember update` and `ember.lock`

`ember update` fetches the packages that have a `source`, shows what they may
do, and asks before it writes `ember.lock`:

```text
$ ember update
cron: new, github.com/ember-cm/ember/cron@0.1.0
  + cron.env may read /etc/cron.d/*
  + cron.env may run crontab
  + cron.env may run in check mode crontab -l
  + cron.env may write /etc/cron.d/*
  + cron.job may read /etc/cron.d/*
  + cron.job may run crontab
  + cron.job may run in check mode crontab -l
  + cron.job may write /etc/cron.d/*

write ember.lock? [y/N]
```

`ember update cron` updates only that namespace. After a version change,
only the differences are listed:

```text
app: 1.0.0 → 1.1.0 (https://example.org/packages/app)
  + app.deploy may read /srv/app/**
  - app.deploy may no longer run systemctl restart app
```

| Shown | Meaning |
|---|---|
| `new` | the namespace had no pin |
| `capabilities unchanged` | the new files may do the same as the pinned ones |
| `republished` | the files differ from the pinned ones, though the version is the same |
| `… is no longer in ember.yml, so its pin goes` | the declaration was removed (only when no names are given) |

`ember.lock` sits next to `ember.yml` and pins each package by the sha256 of
its two files. Keep it with the project:

```yaml
# Written by `ember update`: the packages ember.yml takes from a source, pinned by hash.
cron:
  source: "github.com/ember-cm/ember/cron"
  version: "0.1.0"
  manifest: sha256:...
  code: sha256:...
```

`ember check` and `ember run` use only pinned files. A declaration without a
pin, or with a version or source other than the pinned one, is an error that
names the `ember update` to run. Files are downloaded when they are not
cached and must match their hash; a file that changed on the server is an
error until `ember update` pins it again. Fetched files are cached in
`~/.cache/ember/packages` (or under `XDG_CACHE_HOME`); `SSL_CERT_FILE` names
extra CA certificates for the downloads.

## Capabilities

Each module declares what it may do on a host. The agent refuses anything
else, so a task fails when its module reaches outside them.

| Key | Shown as | Allows |
|---|---|---|
| `read` | read | reading and inspecting files matching these paths |
| `write` | write | writing and removing files matching these paths, and reading them |
| `run` | run | running commands that start with these words |
| `run_while_checking` | run in check mode | running commands that start with these words, also in check mode |
| `api` | api | HTTP requests over these Unix sockets |
| `connect` | connect | connections to these `host:port` addresses or Unix sockets |

In paths, `*` matches within one part of a path and `**` matches any number
of parts. A `{name}` in a path, address or command is filled with the
task's argument `name` when the task runs, so a module can be limited to the
directory or server a task names:

```yaml
# from the mysql package
capabilities:
  connect: ["{login_unix_socket}", "{login_host}:{login_port}"]
```

A task fails when such an argument is empty or contains `*`.

Each package page lists its capabilities, and `ember update` shows every one
that a new pin adds or drops, with `{name}` left in place. Since the lock
pins the manifest by hash, the capabilities cannot change without a new
`ember update`.

In check mode, file writes are kept in memory and not made, only commands
listed for check mode run, and only `GET` and `HEAD` requests go to an `api`
socket. Connections are not limited, so a module that connects to a server
must itself send no changes in check mode. See
[Check mode and diffs](check-mode.md).
