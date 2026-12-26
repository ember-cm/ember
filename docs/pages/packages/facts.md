# facts

Ember modules that report facts about a host: `facts.services` lists its
systemd services, `facts.packages` its installed packages. Neither
changes anything, and both run in check mode.

```yaml
# ember.yml
modules:
  facts: {source: github.com/ember-cm/ember/facts, version: 0.1.0}
```

## facts.services

```yaml
- facts.services:
  register: found
- debug:
    msg: "nginx is {{ found.services['nginx.service'].state }}"
  when: "'nginx.service' in found.services"
```

<!-- ember:result services -->
| Field | Type | |
|---|---|---|
| `services` | map of map | each service by unit name, such as `ssh.service`, with `active` (`active`, `inactive`, `failed`, …), `state` (`running`, `exited`, `dead`, …) and `enabled` (`enabled`, `disabled`, `static`, `masked`, …, or `unknown`) |
<!-- /ember -->

A service that systemd has not loaded, such as a disabled one that never
ran, is listed as `inactive` and `dead`.

<!-- ember:capabilities services -->
| | |
|---|---|
| run in check mode | `systemctl list-units --type=service --all --plain --no-legend --no-pager`, `systemctl list-unit-files --type=service --plain --no-legend --no-pager` |
<!-- /ember -->

## facts.packages

```yaml
- facts.packages:
  register: installed
- debug:
    msg: "nginx {{ installed.packages.nginx.version }}"
  when: "'nginx' in installed.packages"
```

<!-- ember:result packages -->
| Field | Type | |
|---|---|---|
| `packages` | map of map | each installed package by name, with `version` and `arch`; for a package installed in several versions or for several architectures, the first the package database lists |
<!-- /ember -->

The module reads the package database the host has: dpkg's on Debian and
Ubuntu, apk's on Alpine, rpm's on Fedora, RHEL and their relatives, and
pacman's on Arch. From dpkg, only packages that are fully installed are
listed, not those removed with their configuration kept.

<!-- ember:capabilities packages -->
| | |
|---|---|
| read | `/var/lib/dpkg/status`, `/lib/apk/db/installed`, `/usr/bin/rpm`, `/usr/bin/pacman` |
| run in check mode | `rpm -qa --qf`, `env LC_ALL=C pacman -Qi` |
<!-- /ember -->
