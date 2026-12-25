# systemd

Starts, stops, restarts and reloads systemd units, and enables or disables
them at boot.

```yaml
- systemd:
    name: app
    state: started
    enabled: true
  become: true

- systemd:
    name: nginx
    state: reloaded
  become: true
```

The task needs `state`, `enabled` or `daemon_reload`. When systemd reports
that a unit file changed, or a drop-in under `<unit>.d` is not loaded yet,
the unit files are reloaded before the unit is touched and the task counts as
changed. `daemon_reload: true` without `name` always reloads them.

`state: started` and `stopped` only act when the unit is not in that state
already. A missing unit fails the task, and so does `enabled` on a masked
unit. Units that cannot be enabled, such as static ones, count as enabled.
The task needs `become: true`.

<!-- ember:args systemd -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | text |  | the unit, such as `nginx` or `backup.timer`; required with `state` or `enabled` |
| `state` | `started`, `stopped`, `restarted`, `reloaded` |  | `restarted` always restarts; `reloaded` starts a unit that is not running |
| `enabled` | bool |  | whether the unit starts at boot |
| `daemon_reload` | bool | `false` | without `name`, reload systemd's unit files; with `name` they are reloaded when the unit needs it anyway |
<!-- /ember -->

## Result

<!-- ember:result systemd -->
| Field | Type | |
|---|---|---|
| `name` | text | the unit; missing when no `name` was given |
| `active` | bool | whether the unit is running after the task |
| `enabled` | bool | whether the unit is enabled; true for static units and others that cannot be enabled |
<!-- /ember -->

In check mode `systemctl` only reads. A unit that does not exist yet, for
example because an earlier task would install it, makes the result unknown
instead of failing the task.
