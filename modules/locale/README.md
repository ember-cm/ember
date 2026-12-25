# locale

Ember modules for locales: `locale.generate`. It switches a locale on or off
in `/etc/locale.gen` and runs `locale-gen`, as on Debian.

```yaml
# ember.yml
modules:
  locale: {source: github.com/ember-cm/ember/locale, version: 0.1.0}
```

## locale.generate

```yaml
- locale.generate:
    name: de_DE.UTF-8
  become: true
```

<!-- ember:args generate -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | text | required | a locale listed in `/etc/locale.gen`, such as `en_US.UTF-8` |
| `state` | `present`, `absent` | `present` | `present` generates it, `absent` removes it |
<!-- /ember -->

The host needs the `locales` package. `locale -a` decides whether a locale
exists, so `en_US.UTF-8` and `en_US.utf8` are the same.

## Capabilities

<!-- ember:capabilities -->
| | |
|---|---|
| read | `/etc/locale.gen` |
| write | `/etc/locale.gen` |
| run | `locale-gen` |
| run in check mode | `locale -a` |
<!-- /ember -->
