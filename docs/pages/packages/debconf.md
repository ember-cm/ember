# debconf

Ember modules for debconf: `debconf.selection`. It answers a package's
configuration question ahead of time, as `debconf-set-selections` does, so the
package installs without asking.

```yaml
# ember.yml
modules:
  debconf: {source: github.com/ember-cm/ember/debconf, version: 0.1.0}
```

## debconf.selection

```yaml
- debconf.selection:
    name: tzdata
    question: tzdata/Areas
    vtype: select
    value: Europe
  become: true
```

<!-- ember:args selection -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | text | required | the package |
| `question` | text | required | the question, such as `tzdata/Areas` |
| `vtype` | `boolean`, `error`, `multiselect`, `note`, `password`, `seen`, `select`, `string`, `text`, `title` | required | the question's type |
| `value` | any, secret | required | the answer; `true` or `false` for `boolean`, a list for `multiselect` |
| `unseen` | bool | `false` | leave the question unseen, so an interactive install still asks it |
<!-- /ember -->

The current answer is read with `debconf-communicate`, so passwords are
compared too and set only when they differ. The order of a `multiselect`
answer does not matter.

## Capabilities

<!-- ember:capabilities -->
| | |
|---|---|
| run | `debconf-set-selections` |
| run in check mode | `debconf-communicate` |
<!-- /ember -->
