# reboot

Reboots the host, waits until it is back and connects again.

```yaml
- reboot:
    reboot_timeout: 900
  become: true
  when: kernel_updated is changed
```

The task always counts as changed. Ember knows the host is back when it
reports a different boot than before. When it does not come back within
`reboot_timeout`, the host is marked unreachable and takes no further tasks.
A task delegated to another host starts the reboot without waiting for it.
The task needs `become: true`.

<!-- ember:args reboot -->
| Argument | Type | Default | |
|---|---|---|---|
| `pre_reboot_delay` | int | `0` | seconds to wait before rebooting; at least 1 |
| `post_reboot_delay` | int | `0` | seconds to wait after the host is back |
| `reboot_timeout` | int | `600` | seconds to wait for the host to come back |
<!-- /ember -->

## Result

<!-- ember:result reboot -->
| Field | Type | |
|---|---|---|
| `rebooted` | bool | whether the host was rebooted |
| `elapsed` | int | seconds from the reboot until the host was back, including `post_reboot_delay` |
<!-- /ember -->

In check mode the host is not rebooted; the task reports the reboot as a
change, with `elapsed` 0.
