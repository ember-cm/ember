# timezone

Sets the system timezone by pointing `/etc/localtime` to a zone under
`/usr/share/zoneinfo`.

```yaml
- timezone:
    name: Europe/Berlin
  become: true
```

When `/etc/timezone` exists, it is updated too. Setting the hardware clock is
not supported yet. The task needs `become: true`.

<!-- ember:args timezone -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | text | required | the timezone, such as `Europe/Berlin` or `UTC`; it must exist under `/usr/share/zoneinfo` |
<!-- /ember -->

## Result

<!-- ember:result timezone -->
| Field | Type | |
|---|---|---|
| `name` | text | the timezone |
<!-- /ember -->

In check mode nothing changes.
