# include_vars

Sets variables for each host from a YAML file. It runs on the controller, once
for each host, without contacting the host.

```yaml
- include_vars: vars/production.yml
  when: env == 'production'
- include_vars:
    file: limits.yml
    name: limits
```

The file can be given alone instead of a map. It is read when the playbook is
loaded, so it must exist before the run, and its name cannot use templates:
write one task per file, each with its own `when`. In a role's tasks, the
file is looked for in the role's `vars` directory first, then beside the task
file.

The file must be a map of variable names and values. The values are rendered
for each host, like those of [`set_fact`](set_fact.md), and last until the run
ends.

<!-- ember:args include_vars -->
| Argument | Type | Default | |
|---|---|---|---|
| `file` | path | required | the YAML file, beside the task file or in the role's `vars` directory |
| `name` | text |  | put all the variables in one map under this name |
<!-- /ember -->
