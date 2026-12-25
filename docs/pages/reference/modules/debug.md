# debug

Shows a message or a value for each host. It runs on the controller, once for
each host, without contacting the host.

```yaml
- debug:
    msg: "release {{ app_version }} goes to {{ app_release }}"
- debug:
    var: deployment.json
```

Give `msg` or `var`, not both. `var` is an expression, as in `when`; `msg` is
rendered like any argument. A value that is not text is shown on one line.
Secret values are hidden.

<!-- ember:args debug -->
| Argument | Type | Default | |
|---|---|---|---|
| `msg` | any |  | the text or value to show |
| `var` | text |  | a variable or an expression to show, written without `{{ }}` |
<!-- /ember -->

A registered result has the shown value in `msg`.
