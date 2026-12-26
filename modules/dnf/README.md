# dnf

An Ember module for RPM packages: `dnf.package` installs, upgrades and
removes packages with dnf on Fedora, RHEL, AlmaLinux, Rocky Linux and
their relatives. It works with dnf 4 and dnf 5.

```yaml
# ember.yml
modules:
  dnf: {source: github.com/ember-cm/ember/dnf, version: 0.1.0}
```

## dnf.package

```yaml
- dnf.package:
    name: [nginx, git]
  become: true
```

<!-- ember:args package -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | list of text |  | package names such as `nginx` |
| `state` | `present`, `latest`, `absent` | `present` | `present` installs what is missing, `latest` also upgrades, `absent` removes |
| `update_cache` | bool | `false` | refresh the repository metadata first |
| `upgrade` | bool | `false` | upgrade every installed package |
<!-- /ember -->

`present` installs the packages that are missing and leaves installed ones
as they are; `latest` also upgrades them to the newest version the
repositories offer. dnf installs what they need as well, but the task lists
only the named packages. `update_cache` runs `dnf makecache` first, and
`upgrade` upgrades every installed package before the named ones are
handled. Names are plain package names: versions, groups and file paths are
not supported.

The module asks `rpm` what is installed and `dnf repoquery` what the
repositories offer, so check mode shows each package and version that would
change. A name that no enabled repository has fails the task; in check mode
with `update_cache` it makes the task unknown, since the refreshed metadata
may have it.

<!-- ember:capabilities package -->
| | |
|---|---|
| run | `dnf install`, `dnf upgrade`, `dnf remove`, `dnf makecache` |
| run in check mode | `rpm -q`, `dnf repoquery` |
<!-- /ember -->
