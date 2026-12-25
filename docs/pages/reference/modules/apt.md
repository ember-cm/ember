# apt

Installs, upgrades and removes Debian packages with `apt-get`. Use
[`apt_repository`](apt_repository.md) or
[`deb822_repository`](deb822_repository.md) to add package sources first.

```yaml
- apt:
    name: [nginx, curl]
    update_cache: true
    cache_valid_time: 3600
  become: true

- apt:
    upgrade: safe
    autoremove: true
  become: true
```

The task needs `name`, `deb`, `update_cache`, `upgrade`, `autoremove` or
`autoclean`. They can be combined: the package lists are updated first, then
`deb`, `name`, `upgrade` and `autoremove` are handled in that order.

`apt-get` runs without questions and waits up to two minutes for the dpkg
lock. With the default `dpkg_options`, configuration files you changed are
kept when a package brings a new version. The task needs `become: true`.

<!-- ember:args apt -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | any |  | a package name or a list of them; `name=version` pins a version and `name:arch` picks an architecture |
| `state` | `present`, `absent`, `latest` | `present` | `latest` also upgrades packages that are installed already |
| `update_cache` | bool | `false` | update the package lists first |
| `cache_valid_time` | int |  | with `update_cache`, skip the update when the package lists are younger than this many seconds |
| `deb` | text |  | a `.deb` file to install, as an absolute path on the host or an https URL; installed unless that version is installed already |
| `upgrade` | any |  | true or `safe` runs `apt-get upgrade`, `full` runs `apt-get dist-upgrade`, false or `no` does neither |
| `autoremove` | bool | `false` | remove packages that were installed as dependencies and are no longer needed |
| `autoclean` | bool | `false` | remove downloaded package files that can no longer be downloaded; never counts as a change |
| `purge` | bool | `false` | remove configuration files too, with `state: absent` or `autoremove` |
| `install_recommends` | bool |  | whether to install recommended packages; the apt configuration decides when left out |
| `dpkg_options` | text | `force-confdef,force-confold` | dpkg `force-` options, separated by commas |
<!-- /ember -->

## Result

<!-- ember:result apt -->
| Field | Type | |
|---|---|---|
| `cache_updated` | bool | whether the package lists were updated |
<!-- /ember -->

In check mode `apt-get` only simulates, and the planned installs, upgrades
and removals are shown as changes. When the package lists would be updated
first, or the host has none yet, a package that cannot be found makes the
result unknown instead of failing the task.
