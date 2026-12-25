# fail

Fails the host with a message. It runs on the controller, once for each host,
without contacting the host.

```yaml
- command: /srv/app/bin/app check-config
  register: config
  changed_when: false
  failed_when: false
- fail:
    msg: "the configuration is broken: {{ config.stderr }}"
  when: config.rc != 0
```

`fail` is mostly used with `when`; [`assert`](assert.md) is shorter when the
condition is the message. The task can also be given with no arguments.

Ember checks the playbook before it contacts any host. A `fail` that would
run then for sure, because it has no `when` or its `when` only reads values
known before the run, is reported by `ember check` and stops `ember run`
before it starts.

<!-- ember:args fail -->
| Argument | Type | Default | |
|---|---|---|---|
| `msg` | text |  | the message; `the task fails on purpose` when left out |
<!-- /ember -->
