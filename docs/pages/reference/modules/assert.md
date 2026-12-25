# assert

Fails the host when a condition is false. It runs on the controller, once for
each host, without contacting the host.

```yaml
- assert:
    that:
      - app_port | int > 1024
      - app_secret | length >= 16
    fail_msg: app_port or app_secret is not set right
```

The conditions are checked in order, and the first false one fails the host
with `fail_msg` and the condition. Use [`fail`](fail.md) to fail with only a
message.

Ember checks the playbook before it contacts any host. An assertion that only
reads values known then, such as inventory variables, and is false, is
reported by `ember check` and stops `ember run` before it starts.

<!-- ember:args assert -->
| Argument | Type | Default | |
|---|---|---|---|
| `that` | any | required | a condition, or a list of conditions, written without `{{ }}` |
| `fail_msg` | text |  | the message when a condition is false |
| `msg` | text |  | the same as `fail_msg`; give only one of them |
| `success_msg` | text |  | the message to show when every condition holds |
<!-- /ember -->
