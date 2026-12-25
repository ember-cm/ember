# command

Runs a program on the host, without a shell. Use [`shell`](shell.md) for
pipes, redirections or variables.

```yaml
- command: systemctl is-active nginx
  register: nginx
  changed_when: false

- command:
    argv: [/usr/local/bin/backup, --to, "{{ backup_dir }}"]
    creates: /var/backups/done
```

The arguments can be given as one line instead of a map. `cmd` or `argv` is
required. A command always counts as changed: use `changed_when` to say when
it does not.

<!-- ember:args command -->
| Argument | Type | Default | |
|---|---|---|---|
| `cmd` | text |  | the command line, split into words like a shell would, without expanding variables, globs or pipes |
| `argv` | list of text |  | the program and its arguments as a list, instead of `cmd` |
| `chdir` | path |  | the directory to run in |
| `creates` | path |  | skip the task when this path exists |
| `removes` | path |  | skip the task when this path does not exist |
| `stdin` | text |  | text to pass on standard input |
<!-- /ember -->

## Result

<!-- ember:result command -->
| Field | Type | |
|---|---|---|
| `rc` | int | the exit code |
| `stdout` | text | the standard output |
| `stderr` | text | the standard error |
| `stdout_lines` | list of text | `stdout` split into lines |
| `stderr_lines` | list of text | `stderr` split into lines |
| `stdout_truncated` | bool | whether `stdout` was cut short because it was too long |
| `stderr_truncated` | bool | whether `stderr` was cut short because it was too long |
<!-- /ember -->

In check mode the command does not run, unless the task has
`check_mode: false`.
