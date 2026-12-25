# set_fact

Sets variables for each host. It runs on the controller, once for each host,
without contacting the host.

```yaml
- set_fact:
    app_release: "/srv/app/releases/{{ app_version }}"
    app_workers: "{{ facts.cpu.count * 2 }}"
```

Each key is the name of a variable, and its value is rendered for the host.
A name must start with a letter or `_` and hold only letters, digits and `_`;
names that Ember sets itself cannot be set. The variables last until the run
ends, also in later plays. A secret value stays secret.

Use [`include_vars`](include_vars.md) to load variables from a file.
