# Projects

A project is a directory with an `ember.yml` at its root. Every command that
takes a playbook looks for `ember.yml` in the playbook's directory and then
in each directory above it, and stops with an error if there is none.

## Layout

```text
site/
├── ember.yml              # project id, packages, secrets key
├── ember.lock             # package pins, written by ember update
├── inventory/
│   ├── hosts.yml          # the default inventory
│   ├── group_vars/
│   │   ├── all.yml
│   │   └── web.yml
│   └── host_vars/
│       └── web1.example.org.yml
├── roles/
│   └── app/
├── templates/
├── files/
└── site.yml               # a playbook
```

| Path | Found relative to |
|---|---|
| `inventory/hosts.yml` | the current directory; another file with `-i` |
| `group_vars/`, `host_vars/` | the inventory file; the project directory for values every inventory shares |
| `roles/` | the playbook named on the command line |
| `templates/`, `files/` | the role, the task file and the playbook, see [below](#files-and-templates) |
| `vars_files`, `import_tasks`, `import_playbook` | the file that names them |

The [inventory](inventory.md) page describes the inventory and its variable
directories.

## ember.yml

```yaml
id: 3f6c1a2e-8b4d-4c7e-9a15-6d2e8f0b4c71
modules:
  cron: {source: github.com/ember-cm/ember/cron, version: 0.1.0}
  site: {path: modules/site}
secrets:
  recipients:
    - age1…
  key: |
    -----BEGIN AGE ENCRYPTED FILE-----
    …
    -----END AGE ENCRYPTED FILE-----
```

| Key | |
|---|---|
| `id` | the project's id, a lowercase UUID; required |
| `modules` | the packages the project uses, by namespace; see [Packages](packages.md) |
| `secrets` | the project key that `!encrypted` values belong to; see [Secrets](secrets.md) |

Other keys are errors. `ember init [DIR]` writes an `ember.yml` with a new
id and refuses to overwrite one that exists:

```sh
$ ember init
wrote ./ember.yml with id 3f6c1a2e-8b4d-4c7e-9a15-6d2e8f0b4c71
commit ember.yml: every run of this project, from any machine, must use the same id
```

The id names the project on its hosts. Handlers that were notified but did
not run, because a run stopped early, are kept on the host under this id and
run in the next run of the same project. Two projects with different ids do
not see each other's pending handlers.

`secrets` is written by `ember secrets init` and changed by
`ember secrets recipients`; it is not edited by hand.

## ember.lock

`ember update` fetches the packages that `modules` takes from a `source`,
and pins each one in `ember.lock` next to `ember.yml`. A package with a
`source` and no pin, or a pin for another version, is an error until
`ember update` runs again. Packages with a `path` are not pinned. Commit
`ember.lock` with `ember.yml`. See [Packages](packages.md).

## Roles

A role is a directory under `roles/`, next to the playbook. Its name is the
directory's name and cannot contain `/`.

```text
roles/app/
├── tasks/main.yml       # the role's tasks
├── handlers/main.yml    # its handlers
├── defaults/main.yml    # variables with the lowest precedence
├── vars/main.yml        # variables above the play's
├── templates/           # for the template module
└── files/               # for copy and unarchive
```

Every part is optional. Each `main.yml` may also be `main.yaml`, but not
both. Other directories in the role are ignored.

A play uses a role with `roles:` or a task with `import_role:`:

```yaml
- hosts: web
  roles:
    - app
    - {role: nginx, vars: {nginx_port: 8080}, tags: nginx}
  tasks:
    - import_role:
        name: certbot
```

Both are read when the playbook is loaded, before anything runs. A role
that is not found is an error that names the directory it looked in. A role
entry takes `role`, `vars`, `when` and `tags`; see
[Playbook keywords](../reference/keywords.md#role-entries).

The defaults, vars and `vars:` parameters of every role in a play are
merged into the play's variables, so they are visible to all its tasks, not
only the role's. [Variables](variables.md) gives the order.

Inside a role's task files, `include_vars` looks in the role's `vars/`
directory first, then beside the task file. `import_tasks` is relative to
the file that contains it.

Handlers of a role are named within the role: `restart` inside the role,
`app.restart` from outside it. See [Playbooks](playbooks.md).

## Files and templates

A relative `src` of `copy`, `template` or `unarchive` is looked up in this
order, and the first file found is used:

1. in the role: `roles/<role>/<kind>/<src>`, then `roles/<role>/<src>`
2. beside the task file: `<dir>/<kind>/<src>`, then `<dir>/<src>`
3. beside the playbook: `<kind>/<src>`, then `<src>`

`<kind>` is `templates` for `template` and `files` for the others. An
absolute `src` is used as it is. When nothing is found, the error lists
every path it tried.

## YAML

Ember reads its YAML files more strictly than usual:

| Written | |
|---|---|
| `yes`, `no`, `on`, `off` | an error: write `true` or `false`, or quote the text |
| `0644` | an error: quote it, or write `0o644` for an octal number |
| a key twice in one map | an error that names the first one |
| a tag Ember does not know | an error; Ember's tags are listed in [Variables](variables.md#merge-rules) and [Secrets](secrets.md) |

Anchors, aliases and `<<` merge keys work. `<<` takes a map or a list of
maps; keys already in the map win.
