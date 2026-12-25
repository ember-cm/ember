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

<!-- ember:args job -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | text | required | marks the job, as `#Ember: <name>` on the line above it |
| `job` | text |  | the command; required when present |
| `minute` | text |  | the minute field, such as `*/5`; `*` when left out |
| `hour` | text |  | the hour field; `*` when left out |
| `day` | text |  | the day of month field; `*` when left out |
| `month` | text |  | the month field; `*` when left out |
| `weekday` | text |  | the day of week field, such as `1-5`; `*` when left out |
| `special_time` | `reboot`, `yearly`, `annually`, `monthly`, `weekly`, `daily`, `hourly` |  | instead of the five fields |
| `user` | text |  | whose crontab, the login user's when left out; in a cron file the user the job runs as (required there) |
| `cron_file` | text |  | a file name in `/etc/cron.d` instead of a crontab |
| `disabled` | bool | `false` | keep the job commented out |
| `state` | `present`, `absent` | `present` | whether the job exists |
<!-- /ember -->

Jobs are found by their name, so changing the schedule or the command updates
the job in place. A cron file that loses its last line is removed.

<!-- ember:result job -->
| Field | Type | |
|---|---|---|
| `line` | text | the line as written |
<!-- /ember -->

## cron.env

```yaml
- cron.env:
    name: MAILTO
    value: ops@example.org
```

<!-- ember:args env -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | text | required | the variable, such as `MAILTO` |
| `value` | text |  | its value; required when present |
| `user` | text |  | whose crontab, as for `cron.job` |
| `cron_file` | text |  | a file name in `/etc/cron.d` instead of a crontab |
| `state` | `present`, `absent` | `present` | whether the variable is set |
<!-- /ember -->

New variables go at the top, below the variables already there.

<!-- ember:result env -->
| Field | Type | |
|---|---|---|
| `line` | text | the line as written |
<!-- /ember -->

## Capabilities

<!-- ember:capabilities -->
| | |
|---|---|
| read | `/etc/cron.d/*` |
| write | `/etc/cron.d/*` |
| run | `crontab` |
| run in check mode | `crontab -l` |
<!-- /ember -->

Editing another user's crontab or a cron file needs `become: true`.
