# kernel

Ember modules for the Linux kernel: `kernel.module`. It loads and unloads
kernel modules with `modprobe`, and keeps them loaded at boot.

```yaml
# ember.yml
modules:
  kernel: {source: github.com/ember-cm/ember/kernel, version: 0.1.0}
```

## kernel.module

```yaml
- kernel.module:
    name: br_netfilter
    persistent: present
  become: true
```

<!-- ember:args module -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | text | required | the module; `-` and `_` are the same |
| `state` | `present`, `absent` | `present` | `present` loads it, `absent` unloads it |
| `params` | text |  | parameters for loading, such as `hashsize=4096` |
| `persistent` | `present`, `absent`, `disabled` | `disabled` | `present` writes `/etc/modules-load.d/<name>.conf` and, with `params`, `/etc/modprobe.d/<name>.conf`; `absent` removes both; `disabled` leaves them alone |
<!-- /ember -->

A module that is already loaded is not loaded again, so new `params` take
effect at the next boot or after unloading it.

<!-- ember:result module -->
| Field | Type | |
|---|---|---|
| `loaded` | bool | whether the module is loaded after the task |
<!-- /ember -->

## Capabilities

<!-- ember:capabilities -->
| | |
|---|---|
| read | `/proc/modules`, `/sys/module/*`, `/etc/modules-load.d/*`, `/etc/modprobe.d/*` |
| write | `/etc/modules-load.d/*`, `/etc/modprobe.d/*` |
| run | `modprobe` |
<!-- /ember -->
