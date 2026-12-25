# hostname

Sets the host name in `/etc/hostname` and in the running kernel.

```yaml
- hostname:
    name: web1.example.org
  become: true
```

The two are compared and set independently, so a host whose running name
differs from the file is fixed too. `/etc/hosts` is not changed. The task
needs `become: true`.

<!-- ember:args hostname -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | text | required | the host name: letters, digits and `-` in labels separated by `.`, at most 64 characters |
<!-- /ember -->

## Result

<!-- ember:result hostname -->
| Field | Type | |
|---|---|---|
| `name` | text | the host name |
<!-- /ember -->

In check mode nothing changes.
