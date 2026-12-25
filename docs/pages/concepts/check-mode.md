# Check mode and diffs

Ember can look at a run in three ways before it changes anything:

| Command | Connects | Reads the hosts | Changes |
|---|---|---|---|
| `ember check site.yml` | no | no | nothing |
| `ember run --check site.yml` | yes | yes | nothing |
| `ember run --confirm site.yml` | yes | yes | after you answer `y` |
| `ember run site.yml` | yes | yes | yes |

`--diff` adds the content changes of files to `ember run`, with or without
`--check`. See [Command line](../reference/cli.md) for every option.

## ember check

`ember check` reads the inventory, the playbook, its imports and roles, and
builds the plan for every host, as `ember run` does before it connects. It
reports every problem it finds at once and connects to no host:

```text
$ ember check site.yml
site.yml: ok, 2 plays, 14 tasks, 3 hosts
```

What the plan checks is described in
[Playbooks and tasks](playbooks.md#plan-then-run). `ember run` always makes
the same check first, so a run with problems runs nothing.

Encrypted values are only checked to be well formed. `--unlock` opens the
project key and checks with the decrypted values too; see
[Secrets](secrets.md).

## ember run --check

`ember run --check` connects to the hosts, gathers facts if the play uses
them, and runs every task in check mode: modules read the host and report
what they would change, without changing it.

```text
check mode: hosts are read, nothing is changed
connected to 1 of 1 hosts in 0.4 s

play web
~ file  site.yml:3
    + create directory /srv/app/releases/r1
~ copy  site.yml:6
    + create /srv/app/releases/r1/app.conf (12 bytes)
? lineinfile  site.yml:10
    /srv/app/releases/r1/app.conf would be written by an earlier task
? command  site.yml:13
    commands do not run in check mode
? debug  site.yml:16
    reads `conf`, which check mode could not know
? restart app (handler)  site.yml:22
    commands do not run in check mode

done in 0.4 s (check mode)
  web1.example.org  ok 0  changed 2  skipped 4  failed 0  unknown 4
```

Handlers that would be notified run in check mode too. Check mode does not
remember notified handlers on the host, and does not forget pending ones; it
says what a real run would do with them.

### Unknown outcomes

Some tasks cannot know their outcome without an earlier task having run for
real. They are skipped, marked `?`, and counted as `unknown` in the summary
(and as skipped). A registered result of such a task is unknown as well, so
a task that reads it, or a variable `set_fact` made from it, is skipped as
unknown too.

| Case | Reported as |
|---|---|
| `command` and `shell` | `commands do not run in check mode` |
| a task reads an unknown result | ``reads `conf`, which check mode could not know`` |
| a file that an earlier task would write is edited, read or unpacked | `… would be written by an earlier task` |
| a directory that an earlier task would create is searched with `find` | `… would be created by an earlier task` |
| a file's parent directory is missing and no earlier task creates it | `… does not exist yet; a package or command earlier in the run may create it` |
| a systemd unit that does not exist yet | ``the unit `app` does not exist yet`` |
| `until` is not met yet | `` `health.status == 200` is still false; the run would retry up to 10 times`` |

Ember keeps track, per host, of the files, directories and links that
earlier tasks of the run would create or remove, so later file tasks see
them. A directory created by an earlier `file` task can take a link or a
file in a later one, and the later task reports its change as usual. An
`apt` task that names a package the host does not know yet is unknown when
the package lists would be updated first, or when the host has none yet.

A missing parent directory is unknown in check mode, but in a real run it is
an error, unless an earlier task created it.

`until` does not repeat in check mode. A `reboot` reports that it would
reboot, and does not wait.

## check_mode

The `check_mode` keyword sets check mode for a task, block, role entry,
import or play, whatever the command line says:

| | `ember run` | `ember run --check` |
|---|---|---|
| `check_mode: true` | check mode | check mode |
| `check_mode: false` | runs for real | runs for real |

```yaml
- command: /srv/app/bin/version
  register: version
  changed_when: false
  check_mode: false       # read-only, so safe to run in check mode
```

The variable `check_mode` is `true` in `ember run --check`, and during the
check of `ember run --confirm`. It tells the run, not the task: it stays
`true` in a task with `check_mode: false`.

```yaml
- debug:
    msg: this is a dry run
  when: check_mode
```

## --diff

With `--diff`, `copy` and `template` show the changes to a file's content as
a unified diff, both in check mode and in a real run:

```text
~ template  roles/app/tasks/main.yml:4
    ~ replace the content of /srv/app/app.conf (31 bytes)
    --- /srv/app/app.conf (before)
    +++ /srv/app/app.conf (after)
    @@ -1,2 +1,2 @@
     listen = 127.0.0.1
    -port = 8080
    +port = 8081
```

| Case | Shown |
|---|---|
| a new file | a diff from an empty file |
| the content holds a secret | `content hidden because it contains secrets` |
| the task has `secret: true` | no diff |
| the new content is not UTF-8 text | `binary content changed` |
| the old file is larger than 256 KiB or not UTF-8 text | no diff |
| more than 200 lines | the first 200, then `… N more lines` |

Other modules list their changes, such as `+ create directory …`, with or
without `--diff`.

## --confirm

`ember run --confirm` runs the play in check mode first, shows what would
change, and asks before it applies anything:

```text
checking first: nothing is changed until you confirm
…
done in 1.2 s (check mode)
  web1.example.org  ok 4  changed 2  skipped 0  failed 0
  web2.example.org  ok 6  changed 0  skipped 0  failed 0

apply the changes to 2 hosts? [y/N]
```

| Answer | |
|---|---|
| `y` or `yes` | the run starts again for real, over the same connections |
| anything else, or no input | `nothing was changed` |

It does not ask when no host would change and no outcome is unknown; it
prints `nothing to change`. A host that failed during the check is left out
of the real run, and the question says how many were left out.
`--confirm` cannot be combined with `--check`.

## Output

Without `-v`, a task that changed nothing takes one line; a task with
something to show adds the hosts and what happened there.

| Mark | |
|---|---|
| `✓` | ok on every host |
| `~` | changed |
| `✗` | failed |
| `?` | unknown in check mode |
| `•` | a message, such as from `debug` |
| `·` (dimmed) | skipped, with the reason |

Each host shows up to five change lines (`… N more (-v shows all)`), its
diffs, and for a failure the last 20 lines of the output. A failed task also
shows its source lines and where the values it uses are set:

```text
✗ command  site.yml:8
    failed with exit code 1
    | cat: /srv/app/missing: No such file or directory
      ╭─ site.yml:8
    8 │     - command: cat '{{ app_dir }}/missing'
      ╰─ `app_dir` is set in group_vars/all.yml:3
```

| Option | |
|---|---|
| `-v` | every task with its file, line and time; every host and loop item with its outcome; all change lines; the last 20 lines of every task's output; the time taken to gather facts |
| `-vv` | as `-v`, with all of the output |
| `--color` | `auto` (the default), `always` or `never` |

Output of a task with `secret: true` is not shown at any verbosity; see
[Secrets](secrets.md).
