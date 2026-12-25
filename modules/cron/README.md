# cron

Ember modules for cron: `cron.job` and `cron.env`. They edit a user's crontab
through the `crontab` command, or a file in `/etc/cron.d`.

```yaml
# ember.yml
modules:
  cron: {source: github.com/ember-cm/ember/cron, version: 0.1.0}
```

## cron.job

```yaml
- cron.job:
    name: backup
    minute: '30'
    hour: '2'
    job: /usr/local/bin/backup
```

| Argument | Default | |
|---|---|---|
| `name` | required | marks the job, as `#Ember: <name>` on the line above it |
| `job` | required when present | the command |
| `minute`, `hour`, `day`, `month`, `weekday` | `*` | cron fields, such as `*/5` or `1-5` |
| `special_time` | none | `reboot`, `yearly`, `annually`, `monthly`, `weekly`, `daily`, `hourly`; instead of the fields |
| `user` | the login user | whose crontab; in a cron file, the user the job runs as (required there) |
| `cron_file` | none | a file name in `/etc/cron.d` instead of a crontab |
| `disabled` | `false` | keep the job commented out |
| `state` | `present` | `present`, `absent` |

Jobs are found by their name, so changing the schedule or the command updates
the job in place. A cron file that loses its last line is removed.

## cron.env

```yaml
- cron.env:
    name: MAILTO
    value: ops@example.org
```

| Argument | Default | |
|---|---|---|
| `name` | required | the variable |
| `value` | required when present | its value |
| `user`, `cron_file` | | as for `cron.job` |
| `state` | `present` | `present`, `absent` |

New variables go at the top, below the variables already there.

Result of both: `line`, the line as written.

## Capabilities

| | |
|---|---|
| read, write | `/etc/cron.d/*` |
| run | `crontab` |
| run in check mode | `crontab -l` |

Editing another user's crontab or a cron file needs `become: true`.
