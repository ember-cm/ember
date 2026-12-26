# apk

An Ember module for Alpine packages: `apk.package` installs, upgrades and
removes packages with apk on Alpine Linux. It works with apk 2 and apk 3.

```yaml
# ember.yml
modules:
  apk: {source: github.com/ember-cm/ember/apk, version: 0.1.0}
```

## apk.package

```yaml
- apk.package:
    name: [nginx, git]
  become: true
```

<!-- ember:args package -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | list of text |  | package names such as `nginx` |
| `state` | `present`, `latest`, `absent` | `present` | `present` installs what is missing, `latest` also upgrades, `absent` removes |
| `update_cache` | bool | `false` | update the package lists first |
| `upgrade` | bool | `false` | upgrade every installed package |
<!-- /ember -->

`present` installs the packages that are missing and leaves installed ones
as they are; `latest` also upgrades them. `update_cache` runs `apk update`
first, and `upgrade` upgrades every installed package before the named ones
are handled. Names are plain package names; a version pinned in
`/etc/apk/world`, such as `nginx=1.26.2-r0`, stays pinned for `upgrade`,
and `state: latest` replaces it with the plain name.

Every step is simulated with `apk --simulate` first, so check mode shows
each package that would be installed, upgraded or removed, including what
the named ones need. `absent` leaves a package that another one needs, and
reports no change. A name that the package lists do not have fails the
task; in check mode with `update_cache` it makes the task unknown, since
the updated lists may have it.

<!-- ember:capabilities package -->
| | |
|---|---|
| run | `apk add -q`, `apk del -q`, `apk upgrade -q`, `apk update -q` |
| run in check mode | `apk info -e`, `apk add -s`, `apk del -s`, `apk upgrade -s` |
<!-- /ember -->
