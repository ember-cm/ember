# sysctl

Sets a kernel parameter in a sysctl file, so it holds after a reboot, and in
the running kernel.

```yaml
- sysctl:
    name: vm.swappiness
    value: 10
  become: true

- sysctl:
    name: net.ipv4.ip_forward
    value: 1
    sysctl_file: /etc/sysctl.d/90-router.conf
  become: true
```

The setting is written as `name = value`. A line for the same setting is
replaced in place, and later duplicates are removed. Values are compared with
their spaces normalized. The running value is written to `/proc/sys`
directly; when the kernel has no such setting, applying it fails the task.
The task needs `become: true`.

<!-- ember:args sysctl -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | text | required | the setting, such as `vm.swappiness`; `/` is read as `.` |
| `value` | any |  | the value, as text or a number; required when state is present |
| `state` | `present`, `absent` | `present` | `absent` removes the setting from the file and leaves the running value alone |
| `sysctl_file` | path | `/etc/sysctl.d/99-ember.conf` | the file to write the setting to |
| `reload` | bool | `true` | apply the value to the running kernel when the file changed |
| `sysctl_set` | bool | `false` | apply the value to the running kernel even when the file did not change |
<!-- /ember -->

## Result

<!-- ember:result sysctl -->
| Field | Type | |
|---|---|---|
| `name` | text | the setting, with `/` read as `.` |
<!-- /ember -->

In check mode nothing is written.
