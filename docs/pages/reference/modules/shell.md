# shell

Runs a script with a shell on the host. Prefer [`command`](command.md) when
no shell features are needed.

```yaml
- shell: journalctl -u nginx --since today | grep -c error
  register: errors
  changed_when: false
```

The script can be given as one line instead of a map. A script that contains
a secret is refused, because the command line is visible to other users on the
host: pass the secret in `environment` and use it as `$NAME` in the script.

<!-- ember:args shell -->
| Argument | Type | Default | |
|---|---|---|---|
| `cmd` | text | required | the script |
| `executable` | path |  | the shell, as an absolute path; `/bin/sh` when left out |
| `chdir` | path |  | the directory to run in |
| `creates` | path |  | skip the task when this path exists |
| `removes` | path |  | skip the task when this path does not exist |
| `stdin` | text |  | text to pass on standard input |
<!-- /ember -->

## Result

<!-- ember:result shell -->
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

In check mode the script does not run, unless the task has
`check_mode: false`.
