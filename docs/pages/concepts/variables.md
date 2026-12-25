# Variables

Variables come from the inventory, the playbook and its roles, and from
tasks that run. Ember merges them into one map per host, checks every use
before the run, and can show where each value comes from.

## Precedence

From lowest to highest; a later layer wins:

| | Layer | |
|---|---|---|
| 1 | role defaults | `roles/<role>/defaults/main.yml` |
| 2 | inventory | groups, then the host; see [Inventory](inventory.md#precedence) |
| 3 | play variables | the play's `vars`, then its `vars_files` in order |
| 4 | role variables | `roles/<role>/vars/main.yml` |
| 5 | role parameters | `vars` of a role entry |
| 6 | block and task variables | `vars` of a block, an import or a task, from the outside in |
| 7 | values set during the run | `set_fact`, `include_vars`, `register`, the loop variable, `facts` |

Layers 2 and 3 hold for the whole play. Layers 1, 4 and 5 hold only for the
role's own tasks and handlers, also when it comes from `import_role`: other
roles and the play's tasks do not see them. Block and task `vars` hold for
the tasks inside them.

Values set during the run hold for the host until the run ends, also in
later plays, and win over every file. The same name set again replaces
the value.

Built-in variables cannot be defined in any layer; defining one is an
error.

## Merge rules

Maps merge key by key at every depth. Any other value replaces the one
below it, and so do lists:

```yaml
# group_vars/all.yml
app:
  port: 80
  tls: {enabled: false, cert: none}
packages: [curl, git]

# host_vars/web1.example.org.yml
app:
  tls: {enabled: true}
packages: [htop]
```

```yaml
# result for web1.example.org
app:
  port: 80
  tls: {enabled: true, cert: none}
packages: [htop]
```

Tags change the rule for one value:

| Tag | On | |
|---|---|---|
| `!append` | a list | add the items after those below |
| `!prepend` | a list | add the items before those below |
| `!unique` | a list | append, then drop repeated items |
| `!merge_by:<key>` | a list of maps | merge entries with the same `<key>`, append new ones |
| `!replace` | a map or a list | replace the value below instead of merging |
| `!delete` | anything | remove the key, or the item from a list with a rule |
| `!encrypted` | text | an encrypted value; see [Secrets](secrets.md) |

A rule on the first definition of a value holds in every layer above it, so
later layers need no tag. A tag in a later layer applies to that layer only.

```yaml
# group_vars/all.yml
ssh_keys: !append [ops]
users: !merge_by:name
  - {name: alice, groups: !append [sudo]}
  - {name: bob, groups: [dev]}

# group_vars/web.yml
ssh_keys: [deploy]

# host_vars/web1.example.org.yml
users:
  - {name: alice, groups: [web]}
  - !delete {name: bob}
```

```yaml
# result for web1.example.org, in group web
ssh_keys: [ops, deploy]
users:
  - name: alice
    groups: [sudo, web]
```

Inside a list, `!delete` needs a rule on the list: `!delete legacy` removes
the item `legacy`, `!delete {name: bob}` the entry named `bob`. A
`!merge_by` entry tagged `!replace` replaces the whole entry. Every entry of
a `!merge_by:name` list needs a `name` that is text or a number, and one
list cannot name the same entry twice. `!append` on a value that is not a
list is an error; on an empty value it starts a list.

## Templates in values

A value can use templates. It is rendered when it is used, for the host
that uses it, so a group variable can refer to host variables and to
built-in ones:

```yaml
# group_vars/web.yml
motd: "Welcome to {{ inventory_hostname }}"
app_dir: "/srv/app/{{ app_env }}"
```

A value that refers to itself, directly or through others, is an error that
shows the chain. An undefined variable is an error; see
[Templates](templates.md).

## Built-in variables

| Variable | |
|---|---|
| `inventory_hostname` | the host's name in the inventory |
| `inventory_hostname_short` | the name up to the first `.` |
| `group_names` | the host's groups, sorted, without `all` |
| `groups` | every group, with `all`, as a map of group names to their hosts |
| `hostvars` | the inventory variables of every host, by host name |
| `playbook_dir` | the absolute directory of the playbook |
| `facts` | facts of the host; see [below](#facts) |
| `check_mode` | `true` when the run is a check |

`hostvars['db1.example.org'].db_port` reads another host's variables. It
holds what the inventory gives that host, with its built-in variables; not
play variables, facts or results of tasks.

## Facts

`facts` holds what Ember reads from the host:

| Fact | |
|---|---|
| `facts.os.id` | `ID` from `/etc/os-release`, such as `debian` |
| `facts.os.name` | `NAME` from `/etc/os-release` |
| `facts.os.family` | `debian`, `redhat`, `suse`, `arch`, `alpine` or the id |
| `facts.os.version` | `VERSION_ID`, such as `12` |
| `facts.os.major` | the first number of the version, or nothing |
| `facts.os.codename` | `VERSION_CODENAME`, such as `bookworm`, or nothing |
| `facts.os.kernel` | the kernel release |
| `facts.architecture` | `x86_64` or `aarch64` |
| `facts.hostname` | the kernel's host name |
| `facts.cpu.count` | the number of processors |
| `facts.memory.total_mb` | the memory in MiB |
| `facts.service_manager` | `systemd`, or the name of process 1 |
| `facts.user.name`, `.uid`, `.gid`, `.home` | the user the agent runs as |

Facts are gathered only for plays that use them, once per host for the
whole run, before the play's first task. A fact that does not exist, such
as `facts.os.codenam`, is an error before the run.

## Setting variables in a play

`set_fact` sets variables for each host; `include_vars` sets them from a
file; `register` keeps a task's result:

```yaml
- set_fact:
    app_release: "/srv/app/releases/{{ app_version }}"
- command: cat /srv/app/VERSION
  register: deployed
  changed_when: false
- debug:
    msg: "running {{ deployed.stdout }}"
```

Before the run, Ember does not know what a task will return, so it checks
uses of a registered result against the fields the module returns. A
misspelled field is an error before anything runs. See
[Playbooks](playbooks.md) for `register` with loops.

The names of built-in variables cannot be set or registered. See the
[`set_fact`](../reference/modules/set_fact.md) and
[`include_vars`](../reference/modules/include_vars.md) modules.

## Seeing the result

`ember vars` prints a host's merged variables:

```sh
$ ember vars --host web1.example.org
app:
  port: 8080
  user: www
  tls:
    enabled: true
db_password: <secret>
motd: Welcome to {{ inventory_hostname }}
```

Without `--playbook` it shows the inventory layers. With `--playbook` it
adds the variables of the play that runs on the host; `--play <name>` picks
one when several do, and `--role <name>` adds that role's defaults, variables
and parameters. `--render` renders
templates in the values. Secrets are always shown as `<secret>`. The output
is YAML that reads back to the same values.

`ember explain` shows one variable and where each part comes from:

```sh
$ ember explain app --host web1.example.org
app:               # host_vars/web1.example.org.yml:2:3
  port: 8080       # host_vars/web1.example.org.yml:2:9
  user: www        # group_vars/all/main.yml:3:9
  tls:             # group_vars/web.yml:2:8
    enabled: true  # group_vars/web.yml:2:18
```

Dots reach into maps and lists, such as `app.port` or `users.0.groups`.
`explain` takes `--playbook` and `--play` too.
