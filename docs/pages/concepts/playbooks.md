# Playbooks and tasks

A playbook is a YAML list of plays. A play names the hosts to run on and the
tasks to run there. Every keyword is listed in
[Playbook keywords](../reference/keywords.md); this page explains how they
work together.

```yaml
# site.yml
- name: web servers
  hosts: web
  become: true
  vars:
    app_port: 8080
  roles:
    - nginx
  tasks:
    - template:
        src: app.conf.j2
        dest: /etc/nginx/conf.d/app.conf
      notify: nginx.reload
    - systemd:
        name: nginx
        state: started
        enabled: true

- import_playbook: db.yml
```

A play runs its parts in this order:

| Part | |
|---|---|
| `pre_tasks` | tasks before the roles |
| `roles` | the tasks of each role, in the order listed |
| `tasks` | the play's own tasks |
| `post_tasks` | tasks after `tasks` |
| handlers | the handlers that were notified, at the end |

`hosts` takes a pattern such as `web:!web3` or a list of patterns; see
[Inventory](inventory.md). `import_playbook` adds the plays of another
playbook, relative to the importing one. Facts are gathered from a host only
when a play uses `facts`, once per run; see [Variables](variables.md).

## Plan, then run

`ember run` does not connect to any host until the whole run has been
checked. It reads the inventory, the playbook, every imported file and role,
and builds a plan for each host. Every problem it finds is reported at once,
with its file, line and column:

```text
error: site.yml:6:15: no handler answers to `restart`
  hint: handlers are named within their role: `restart` inside the role, `nginx.restart` from elsewhere
error: site.yml:8:16: a value is undefined: `app_prot` is undefined
  hint: not defined: `app_prot`
  on: web1.example.org, web2.example.org
2 problems found; nothing was run
```

A problem found for particular hosts lists them under `on:`.

`ember check` builds the same plan and stops there; see
[Check mode and diffs](check-mode.md).

The plan checks, among others:

- unknown keywords, modules and module arguments, and argument values such
  as relative paths where an absolute one is needed
- every template, for each host, against that host's variables
- that every `notify` reaches a handler, and that every handler in the
  play's own `handlers` is notified somewhere
- host patterns, `--limit` and `--tags`, with a hint for a near miss
- `delegate_to` targets and `become_user` names
- `assert` and `fail` tasks whose outcome is already known; these report
  `this assertion would fail: …` or `this host would fail here: …`
- source files of `copy`, `template` and `unarchive`

A value that is only known at run time is checked by its shape. Ember knows
which fields each module returns, so a registered result can be checked
before the task has run:

```yaml
- command: id -u
  register: uid
  changed_when: false
- command: echo {{ uid.stdot }}
```

```text
error: site.yml:4:16: a value is undefined: `uid.stdot` is undefined
  hint: `uid` has no `stdot`; it has changed, failed, skipped, skip_reason, msg, rc, stdout, stderr, …
```

The same holds for `facts`, for items of a loop over a known list, and for
variables set with `set_fact`. A task whose `when` is false for a host before
the run is not checked for that host.

## Lockstep

Ember runs a play's tasks in lockstep: a task runs on all hosts of the play
at the same time, and the next task starts when it has finished on every
host. The output shows each task once, with the result of every host.

A host that fails a task stops: it runs no further tasks, and no later plays
unless they do not need the play it failed in (see [needs](#needs)). The
other hosts go on. A host that cannot be reached is reported and the run
goes on with the others. When any host did not finish, `ember run` ends with
`error: 1 host did not finish` and a non-zero exit code.

### serial

`serial` runs the play on a few hosts at a time. Each batch runs the whole
play, handlers included, before the next batch starts.

```yaml
- hosts: web
  serial: 2        # or a percentage, such as 25%
  tasks:
    - apt:
        name: nginx
```

A percentage is of the play's hosts, rounded down, and at least one host.
When every host of a batch fails, the later batches do not run.

### any_errors_fatal

With `any_errors_fatal: true` on a play, a failure on one host stops every
host, including the later batches and plays. On a task or a block, only a
failure of that task, or of a task in the block, does so. A failure that a
`rescue` catches does not count.

```text
stopping: a host failed, so the 3 other hosts do not go on
```

### needs

Each play needs the play before it: a host that did not finish one play runs
no later ones. `needs` names the plays above that a play needs instead, so a
failure stops only the plays that depend on it.

```yaml
- name: packages
  hosts: all
  tasks: [...]
- name: app
  hosts: app
  needs: [packages]
  tasks: [...]
- name: monitoring
  hosts: all
  needs: []
  tasks: [...]
```

A host that failed in `packages` does not run `app`, nor a play that needs
`app`, but it runs `monitoring`, which needs nothing. A play without `needs`
needs the play before it, so the chain goes on from there. The output names
the hosts that a play with `needs` leaves out:

```text
play app
  app1  left out: it did not finish `packages`, which this play needs
```

A play can read registered results and `set_fact` values only from plays it
needs, directly or through other plays; anything else is an error before the
run. The plays still run one after the other, in the order of the file.
`needs` takes only names of plays above, and those names must be unique.

## Tasks

A task names one module and its arguments, plus keywords:

```yaml
- name: configure the app
  template:
    src: app.conf.j2
    dest: /srv/app/app.conf
  when: app_version is defined
  register: configured
  notify: restart app
```

A task without `name` is shown by its module name. Modules with a dot, such
as `cron.job`, come from [packages](packages.md); all others are built in
and listed in [Built-in modules](../reference/modules/index.md).

### when

`when` takes an expression without `{{ }}`, `true` or `false`, or a list of
them that must all hold. A `when` on a block, a role entry or an import
applies to every task inside it.

```yaml
- apt:
    name: nginx
  when:
    - facts.os.family == 'debian'
    - "'web' in group_names"
```

### register

`register` keeps the task's result for the host, for later tasks and plays.
Every result has `changed`, `failed` and `skipped`, a skipped one also
`skip_reason`, and each module adds its own fields, listed on its reference
page.

```yaml
- stat:
    path: /srv/app/current
  register: current
- command: /srv/app/current/bin/migrate
  when: current.stat.exists
```

`changed_when` and `failed_when` take conditions like `when` and decide the
task's outcome. They can read the task's own registered result:

```yaml
- command: /srv/app/bin/check
  register: checked
  changed_when: false
  failed_when: "'error' in checked.stdout"
```

`ignore_errors: true` lets a host go on after the task failed; the summary
counts it as `ignored`.

### loop

`loop` takes a list, or a template that gives one. The task runs once per
item, with the item as `item`. `when` is checked for each item, and every
item runs even when an earlier one failed.

```yaml
- user:
    name: "{{ user.name }}"
    shell: "{{ user.shell }}"
  loop: "{{ users }}"
  loop_control:
    loop_var: user      # instead of item
    index_var: i        # 0, 1, 2, …
    label: "{{ user.name }}"
  register: created
```

A registered loop has `changed`, `failed` and `skipped` for the task as a
whole, and `results`, a list with the result of each item; each result also
holds the item under the loop variable's name.

### until

`until` repeats a task until a condition holds. It needs `register`.
`retries` (3 when left out, at most 100) is how often it repeats, so a task
runs at most `retries + 1` times; `delay` is the seconds between attempts
(5 when left out, at most 3600). The result gets `attempts`.

```yaml
- uri:
    url: http://127.0.0.1:8080/health
  register: health
  until: health.status == 200
  retries: 10
  delay: 2
```

### set_fact and include_vars

[`set_fact`](../reference/modules/set_fact.md) and
[`include_vars`](../reference/modules/include_vars.md) set variables for each
host, on the controller. The values last until the run ends, also in later
plays. [`assert`](../reference/modules/assert.md),
[`debug`](../reference/modules/debug.md),
[`fail`](../reference/modules/fail.md),
[`pause`](../reference/modules/pause.md) and
[`meta`](../reference/modules/meta.md) also run on the controller.

## Handlers

Handlers are tasks in a play's or a role's `handlers`. A task notifies a
handler with `notify`; the handler runs when the task reported a change.
A handler runs once per host however often it was notified.

```yaml
# roles/nginx/tasks/main.yml
- template:
    src: nginx.conf.j2
    dest: /etc/nginx/nginx.conf
  notify: reload

# roles/nginx/handlers/main.yml
- name: reload
  systemd:
    name: nginx
    state: reloaded
- name: restart
  listen: config changed
  systemd:
    name: nginx
    state: restarted
```

| Rule | |
|---|---|
| Names | a handler needs a `name`; names cannot be templated |
| Role scope | inside a role, `reload` is the role's handler; elsewhere it is `nginx.reload` |
| `listen` | other names that notify the handler too |
| When | at the end of the play, or of each batch with `serial` |
| Order | the order they are defined in: the roles' handlers in role order, then the play's |
| Chains | a handler can notify handlers defined after it |
| Unused | a play handler that nothing notifies is an error; a role handler is not |

`meta: flush_handlers` runs the handlers notified so far, there and then:

```yaml
- template:
    src: app.conf.j2
    dest: /srv/app/app.conf
  notify: restart app
- meta: flush_handlers
- uri:
    url: http://127.0.0.1:8080/health
```

### Pending handlers

A notified handler is remembered on the host until it has run. When a run
stops before the handler ran, for example because a later task failed, the
next run that includes the handler runs it, even if nothing changes this
time:

```text
handlers notified by earlier runs that did not finish
  web1.example.org  since 2026-12-01 14:02 UTC: handler nginx.reload
```

The record is kept per project id, under `/var/lib/ember/pending` when the
agent logs in as root and under `~/.local/state/ember/pending` otherwise. A
pending handler whose role or playbook is part of this run but which no
longer exists there is forgotten; one from a role or playbook outside this
run stays pending. Check mode remembers nothing and forgets nothing.

`meta: end_play` and `meta: end_host` also leave out the handlers; what was
notified stays pending for the next run.

## Blocks

A block groups tasks so that keywords apply to all of them. `rescue` runs on
the hosts where a task of the block failed, and `always` runs afterwards in
any case.

```yaml
- block:
    - command: /srv/app/bin/migrate
    - systemd:
        name: app
        state: restarted
  rescue:
    - command: /srv/app/bin/rollback
  always:
    - file:
        path: /srv/app/migrating
        state: absent
  become: true
  become_user: deploy
```

| Block failed? | `rescue` | `always` | Host afterwards |
|---|---|---|---|
| no | does not run | runs | goes on |
| yes, with `rescue` | runs | runs | goes on, counted as `rescued` |
| yes, without `rescue` | — | runs | fails |
| yes, and `rescue` fails | runs | runs | fails |

Blocks can be nested. Handlers cannot hold blocks.

## Imports

`import_tasks` reads a task file, `import_role` the tasks of a role. Both are
read before the run, so their file names cannot be templated. A relative
file is found next to the file that imports it.

```yaml
- import_tasks: tasks/users.yml
  when: manage_users
  tags: users
- import_role:
    name: nginx
```

An imported role brings its handlers, defaults and vars, as a role in
`roles` does. There is no `include_tasks` or `include_role`.

## Tags

`--tags` runs only tasks with one of the given tags, `--skip-tags` leaves
them out. Tags on a play, block, role entry or import apply to every task
inside.

```yaml
- import_role:
    name: nginx
  tags: web
- command: /srv/app/bin/debug-dump
  tags: [never, debug]
```

| Tag | |
|---|---|
| `always` | runs unless it is skipped by name with `--skip-tags` |
| `never` | runs only when one of its other tags is given to `--tags` |

A tag given to `--tags` or `--skip-tags` that no task has is an error.
`meta: flush_handlers` always runs.

## timeout

`timeout` stops a task that runs too long. After that many seconds, Ember
kills the programs the task started on the host, with everything they
started in turn, and the task fails with `the task timed out after 600 s`.
`ignore_errors` and `rescue` handle that as any other failure.

```yaml
- command: /usr/local/bin/backup
  timeout: 600
```

The limit applies to each loop item and each `until` attempt. It covers
programs only: a module that does its work without one, such as a download
with `get_url`, uses its own `timeout` argument. On a block or play, it is
the limit of each task inside.

## Starting later and stepping

`--start-at-task NAME` leaves out every task before the first one named
`NAME`, across all plays; earlier plays without it are left out whole. The
name is the task's `name` as written, and a name that no task has is an
error. Variables that the left-out tasks would register are missing, so a
later task that reads them fails.

`ember run --step` asks before each task: `y` runs it, `n` leaves it out,
and `c` runs it and the rest without asking again.

## delegate_to and run_once

`delegate_to` runs a task on another host from the inventory, or on the
controller with `localhost`, once for each host of the play. The task keeps
the variables of the host it runs for.

```yaml
- command: /usr/local/bin/lb-drain {{ inventory_hostname }}
  delegate_to: lb1.example.org
```

The target must be known before the run: it can be a template, but not one
that reads a task result. A task delegated to `localhost` runs as you, so it
cannot use `become`. Some modules cannot be delegated yet, which the plan
reports.

`run_once: true` runs the task on the first host only, and gives its
registered result and the variables it sets to the other hosts. With
`serial`, it runs once per batch.

```yaml
- command: /srv/app/bin/migrate
  run_once: true
  register: migrated
```

## Not supported yet

`strategy` is read but refused with "not supported yet".
