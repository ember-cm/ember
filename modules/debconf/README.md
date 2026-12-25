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

| Argument | Default | |
|---|---|---|
| `name` | required | the package |
| `question` | required | the question, such as `tzdata/Areas` |
| `vtype` | required | `boolean`, `error`, `multiselect`, `note`, `password`, `seen`, `select`, `string`, `text`, `title` |
| `value` | required | the answer; `true`/`false` for `boolean`, a list for `multiselect` |
| `unseen` | `false` | leave the question unseen, so an interactive install still asks it |

The current answer is read with `debconf-communicate`, so passwords are
compared too and set only when they differ. The order of a `multiselect`
answer does not matter. `value` is treated as a secret.

## Capabilities

| | |
|---|---|
| run | `debconf-set-selections` |
| run in check mode | `debconf-communicate` |
