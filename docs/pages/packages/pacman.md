# pacman

An Ember module for Arch Linux packages: `pacman.package` installs,
upgrades and removes packages with pacman on Arch Linux and its relatives.

```yaml
# ember.yml
modules:
  pacman: {source: github.com/ember-cm/ember/pacman, version: 0.1.0}
```

## pacman.package

```yaml
- pacman.package:
    update_cache: true
    upgrade: true
  become: true
- pacman.package:
    name: [nginx, git]
  become: true
```

<!-- ember:args package -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | list of text |  | package names such as `nginx` |
| `state` | `present`, `latest`, `absent` | `present` | `present` installs what is missing, `latest` also upgrades, `absent` removes |
| `update_cache` | bool | `false` | update the package databases first; needs `upgrade`, since Arch supports only full upgrades |
| `upgrade` | bool | `false` | upgrade every installed package |
<!-- /ember -->

`present` installs the packages that are missing and leaves installed ones
as they are; `latest` also upgrades them. `upgrade` upgrades every
installed package before the named ones are handled. Arch supports only
full upgrades, so `update_cache`, which runs `pacman -Sy`, needs
`upgrade` in the same task: installing packages from newer databases
without upgrading the rest can break the host. Names are plain package
names; groups and package files are not supported.

Every step asks `pacman --print` first, so check mode shows each package
that would be installed, upgraded or removed, including what the named ones
need. A name that the databases do not have fails the task; in check mode
with `update_cache` it makes the task unknown, since the updated databases
may have it.

<!-- ember:capabilities package -->
| | |
|---|---|
| run | `pacman -S --noconfirm`, `pacman -R --noconfirm`, `pacman -Su --noconfirm`, `pacman -Sy --noconfirm` |
| run in check mode | `pacman -Q`, `pacman -S --print`, `pacman -R --print`, `pacman -Su --print` |
<!-- /ember -->
