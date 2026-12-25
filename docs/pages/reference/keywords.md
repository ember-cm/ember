# Playbook keywords

A playbook is a list of plays. Unknown keywords are errors, found by
`ember check` before anything runs.

## Plays

```yaml
- name: web servers
  hosts: web
  become: true
  serial: 25%
  roles:
    - nginx
    - {role: app, vars: {app_port: 8080}}
  tasks:
    - import_tasks: tasks/firewall.yml
```

<!-- ember:keywords play -->
| Keyword | Type | Default | |
|---|---|---|---|
| `name` | text |  | the play's name in the output |
| `hosts` | any | required | the hosts and groups to run on, as text such as `web:!web3` or a list |
| `needs` | list of text |  | names of plays above that this play needs; a host that did not finish one of them is left out. Without it, the play needs the play before it |
| `vars` | map of any |  | variables for every task of the play |
| `vars_files` | list of path |  | files of variables, relative to the playbook |
| `roles` | list of any |  | roles to run before `tasks`, by name or as `{role: name, vars: …, when: …, tags: …}` |
| `pre_tasks` | list of any |  | tasks to run before the roles |
| `tasks` | list of any |  | tasks to run after the roles |
| `post_tasks` | list of any |  | tasks to run after `tasks` |
| `handlers` | list of any |  | tasks that run once when notified, at the end of the play or at `meta: flush_handlers` |
| `become` | bool |  | run the tasks as another user |
| `become_user` | text |  | the user to become; `root` when left out |
| `become_method` | `sudo`, `doas`, `su` |  | how to become the user; `connection.become` when left out |
| `environment` | map of text |  | environment variables for every task |
| `serial` | any |  | run the hosts in batches of this many hosts, or of a percentage such as `25%` |
| `any_errors_fatal` | bool |  | stop every host when a task fails on one |
| `tags` | any |  | tags for every task of the play |
| `check_mode` | bool |  | `true` runs every task in check mode, `false` runs them for real even with `--check` |
| `timeout` | int |  | stop the programs of each task after this many seconds and fail the task |
<!-- /ember -->

## Tasks

Every task, block and import takes these keywords. Keywords of a play, a
role entry, a block or an import apply to every task inside it.

<!-- ember:keywords task -->
| Keyword | Type | Default | |
|---|---|---|---|
| `name` | text |  | the task's name in the output |
| `when` | any |  | a condition, or a list of conditions that must all hold; skip the task otherwise |
| `tags` | any |  | a tag or a list of tags, for `--tags` and `--skip-tags` |
| `become` | bool |  | run the task as another user |
| `become_user` | text |  | the user to become; `root` when left out |
| `become_method` | `sudo`, `doas`, `su` |  | how to become the user; `connection.become` when left out |
| `check_mode` | bool |  | `true` runs the task in check mode, `false` runs it for real even with `--check` |
| `environment` | map of text |  | environment variables for the task |
| `delegate_to` | text |  | run the task on this host, or on the controller with `localhost`, for each host of the play |
| `run_once` | bool |  | run the task on the first host only and give its result to all hosts, per batch with `serial` |
| `vars` | map of any |  | variables for this task only |
| `secret` | bool |  | keep the task's values and output out of the output and logs |
| `ignore_errors` | bool |  | carry on with the host when the task fails |
| `any_errors_fatal` | bool |  | stop every host when this task fails on one |
| `timeout` | int |  | stop the task's programs after this many seconds and fail the task |
<!-- /ember -->

A task that runs a module also takes:

<!-- ember:keywords module -->
| Keyword | Type | Default | |
|---|---|---|---|
| `notify` | any |  | a handler, or a list of them, to run when the task changed something |
| `register` | text |  | the variable that keeps the task's result |
| `loop` | any |  | a list, or a template that gives one; the task runs once per item as `item` |
| `loop_control` | map |  | `loop_var` renames `item`, `index_var` names the item's index, `label` is shown instead of the item |
| `changed_when` | any |  | a condition, or a list of them, that decides whether the task changed something |
| `failed_when` | any |  | a condition, or a list of them, that decides whether the task failed |
| `until` | any |  | repeat the task until this condition holds; needs `register` |
| `retries` | int |  | how often `until` repeats the task, at most 100; 3 when left out |
| `delay` | int |  | seconds between repeats, at most 3600; 5 when left out |
<!-- /ember -->

```yaml
- name: wait for the app
  uri:
    url: http://127.0.0.1:8080/health
  register: health
  until: health.status == 200
  retries: 10
  delay: 2
```

## Blocks

<!-- ember:keywords block -->
| Keyword | Type | Default | |
|---|---|---|---|
| `block` | list of any | required | the tasks of the block |
| `rescue` | list of any |  | tasks that run when a task of the block failed |
| `always` | list of any |  | tasks that run after the block whether it failed or not |
<!-- /ember -->

```yaml
- block:
    - command: /srv/app/migrate
  rescue:
    - command: /srv/app/rollback
  always:
    - file: {path: /srv/app/migrating, state: absent}
```

## Handlers

Handlers are module tasks in the play's or a role's `handlers`. A handler
runs once per host however often it was notified.

<!-- ember:keywords handler -->
| Keyword | Type | Default | |
|---|---|---|---|
| `listen` | any |  | other names, or a list of them, that notify this handler |
<!-- /ember -->

## Imports

`import_tasks` reads a task file, `import_role` the tasks of a role, both
before the run.

```yaml
- import_tasks: tasks/users.yml
  tags: users
- import_role:
    name: nginx
```

<!-- ember:keywords import -->
| Keyword | Type | Default | |
|---|---|---|---|
| `name` | text |  | the import's name |
| `when` | any |  | a condition for every imported task |
| `tags` | any |  | tags for every imported task |
| `vars` | map of any |  | variables for every imported task |
<!-- /ember -->

## Role entries

<!-- ember:keywords role -->
| Keyword | Type | Default | |
|---|---|---|---|
| `role` | text | required | the role's name |
| `vars` | map of any |  | variables for the role's tasks |
| `when` | any |  | a condition for every task of the role |
| `tags` | any |  | tags for every task of the role |
<!-- /ember -->
