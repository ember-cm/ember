# Templates

Task arguments, variables and template files use the same template
language, built on [minijinja](https://github.com/mitsuhiko/minijinja):
`{{ }}` for expressions, `{% %}` for statements and `{# #}` for comments.
Templates are rendered on the controller; hosts only see the result.

```yaml
- copy:
    dest: /etc/app/env
    content: |
      PORT={{ app_port }}
      HOSTS={{ groups['web'] | join(',') }}
```

## Values and types

A value that is a single `{{ }}` expression keeps the type of its result.
Anything else renders to text.

| Value | Result |
|---|---|
| `"{{ ports }}"` | the list itself |
| `"{{ app_port + 1 }}"` | the number `8081` |
| `"port {{ app_port }}"` | the text `port 8080` |

Variables can refer to other variables. They are rendered when they are
read, so a variable that nothing reads is never rendered. A variable that
refers to itself, directly or through others, is an error that shows the
chain:

```text
`a` refers to itself
  hint: the chain is a -> b -> a
```

Registered results and decrypted secrets are never rendered again: a
`{{` in a command's output or in a secret stays as it is.

Backslashes inside quoted strings of an expression are literal, so
regular expressions can be written as they are:

```yaml
name: "{{ archive | regex_replace('[.]tar[.]gz$', '') }}"
```

To write `{{` literally, use `{% raw %}…{% endraw %}`.

A template cannot read other template files: `{% include %}`, `{% extends %}`
and `{% import %}` are errors. Repeat a part with a macro in the same file.

## Undefined values are errors

Reading a variable that does not exist is an error, not an empty string.
`ember check` finds these before anything runs and names the variable:

```text
site.yml:12:16: a value is undefined: `app_prot` is undefined
```

A missing key of a map names the keys there are:

```text
`app` has no `prot`; it has `port`, `user`, `tls`
```

Use `default` for values that may be missing, and `is defined` in
conditions:

```yaml
- template:
    src: app.conf.j2
    dest: /etc/app/app.conf
    owner: "{{ app_owner | default('root') }}"
  when: app is defined
```

Results that only exist at run time, such as registered results, are
checked by their shape: `{{ result.stdotu }}` is an error before the run
because the result has no `stdotu`. See [Playbooks](playbooks.md).

## Conditions

`when`, `changed_when`, `failed_when` and `until` take a bare expression,
without `{{ }}`. A list of expressions must all hold.

```yaml
when:
  - facts.os.id == 'debian'
  - app_port | int > 1024
```

`when: "{{ x == 1 }}"` is an error.

## Text files

The [`template`](../reference/modules/template.md) module renders a file,
usually from a role's `templates/`, and writes the result to the host.
In template files the newline after a block tag such as `{% if %}` or
`{% for %}` is removed, and trailing newlines are kept.

```jinja
# {{ managed }}
{% for vhost in vhosts %}
server {{ vhost.name }} {{ vhost.port }}
{% endfor %}
```

## Globals

| Name | |
|---|---|
| `omit` | as the whole value of an argument, leaves the argument out; in a list, leaves the item out |
| `managed` | the text `Managed by Ember: local changes will be overwritten`; a variable named `managed` replaces it |
| `hostvars` | the inventory variables of every host, as `hostvars['db1'].db_port` |
| `env('NAME')` | an environment variable of the controller; an error when it is not set, unless a default is given: `env('NAME', '')` |

```yaml
- user:
    name: deploy
    shell: "{{ deploy_shell | default(omit) }}"
```

`hostvars` holds a host's inventory variables, including `group_vars` and
`host_vars`, and built-in names such as `inventory_hostname`. It does not
hold facts, play variables or registered results.

A value read with `env()` is treated as a [secret](secrets.md), and so is
everything made from it.

## Lookups

Lookups are functions that read from the controller, the machine that runs
Ember:

| Function | |
|---|---|
| `file('name')` | the text of a file, without its final newlines |
| `template('name.j2')` | a template file, rendered with the task's variables |
| `pipe('command')` | what a command prints, without its final newlines; it runs with `/bin/sh` in the playbook's directory |
| `password('path', length=20, chars=[…])` | the password stored in a file; when the file does not exist, a new random password is written to it with mode `0600` |

`file()` and `template()` look for a relative name the way `copy` and
`template` look for `src`: in the role's `files/` or `templates/`
directory, next to the file the expression is written in, then in the
playbook's directory. `password()` takes a path relative to the playbook's
directory.

```yaml
- copy:
    content: "{{ file('authorized_keys') }}"
    dest: /home/deploy/.ssh/authorized_keys
- user:
    name: app
    password: "{{ password('secrets/app.txt') | password_hash('sha512', app_salt) }}"
```

`chars` takes names of character sets, `ascii_letters`, `ascii_lowercase`,
`ascii_uppercase`, `digits`, `hexdigits` and `punctuation`, or the
characters themselves; the default is `['ascii_letters', 'digits', '.,:-_']`.

What `pipe()` and `password()` return is treated as a [secret](secrets.md).
`ember check` runs no commands and writes no passwords, so their values are
unknown there; a password file that exists already is read. A run in check
mode runs each command but writes no password files. A command runs once per
run, however many hosts and tasks use it, and a command that fails is an
error.

## Filters

minijinja's built-in filters are available, such as `default`, `join`,
`length`, `first`, `last`, `list`, `map`, `selectattr`, `replace`, `trim`,
`reverse`, `format` and `string`. Ember adds these:

| Filter | |
|---|---|
| `bool` | `true` for `true`, `1` and the text `yes`, `on`, `1` or `true` in any case; `false` otherwise |
| `int(default)` | a number from text or a float; text may use `_`, and `base=16`, `8` or `2` with `0x`, `0o` or `0b`; an error without a default when it cannot convert |
| `b64encode`, `b64decode` | base64 of UTF-8 text |
| `to_yaml` | block-style YAML, keys in their order, ending in a newline |
| `from_yaml` | parse YAML text holding one document, without tags |
| `to_json` | compact JSON, keys in their order |
| `to_nice_json(indent=4)` | indented JSON with sorted keys |
| `from_json` | parse JSON text |
| `json_query(expression)` | select from a value with a [JMESPath](https://jmespath.org) expression; a literal in backticks is JSON, so text is written `` `"admin"` `` or `'admin'` |
| `dict2items` | a map as a list of `{key, value}`; `key_name` and `value_name` rename them |
| `items2dict` | the reverse of `dict2items`, with the same options |
| `combine(*maps)` | maps merged left to right; `recursive=true` merges nested maps; `list_merge` is `replace` (default), `keep`, `append` or `prepend` |
| `flatten(levels)` | nested lists made flat, all levels when left out; drops nulls unless `skip_nulls=false` |
| `subelements(path)` | pairs of each item and each entry of its list at `path`; `skip_missing=true` skips items without it |
| `regex_replace(pattern, replacement)` | replace matches; `\1` and `\g<name>` in the replacement; `ignorecase`, `multiline`, `count` |
| `regex_search(pattern, *groups)` | the first match, or the given groups such as `'\1'` as a list; none when nothing matches |
| `regex_findall(pattern)` | every match as a list; with one group, that group of each match; with several, a list of them per match |
| `basename`, `dirname` | the last part of a path, or everything before it |
| `hash(algorithm)` | the hex digest of text: `sha1` (default), `sha256`, `sha512` or `md5` |
| `checksum` | the same as `hash('sha1')` |
| `union(list)`, `intersect(list)`, `difference(list)`, `symmetric_difference(list)` | set operations on two lists, in the order of the first, without duplicates |
| `ipaddr(query)` | an address or network such as `10.0.0.5/24`, or `false` when the value is not one; a list keeps only those that are. `address`, `network`, `netmask`, `prefix`, `broadcast`, `subnet` and `size` give that part; `private` and `public` keep matching addresses; a number gives that address of the network, such as `10.0.0.3/24` for `3` |
| `ipv4(query)`, `ipv6(query)` | like `ipaddr`, for one IP version only |
| `quote` | quote text for a shell |
| `urlencode` | percent-encode text; a map or a list of pairs becomes a query string `a=1&b=x+y` |
| `ternary(yes, no, none)` | `yes` when the value is true, `no` otherwise, `none` (when given) for a null value |
| `mandatory(message)` | an error when the value is undefined |
| `random` | an item of a list, or a number below an integer with `start` and `step`; `seed=` makes it repeatable |
| `password_hash(kind, salt)` | a crypt hash, `sha512` (default) or `sha256`, with `rounds=`; a random salt when none is given |
| `comment(style)` | text as a comment block: `plain` (default), `erlang`, `c`, `cblock` or `xml`; `decoration`, `prefix`, `postfix`, `beginning`, `end` and their counts adjust it |

```yaml
ip_suffix: "{{ 250 | random(seed=inventory_hostname) }}"
password: "{{ deploy_password | password_hash('sha512', deploy_salt) }}"
```

`password_hash` is computed during the run only; `ember check` treats the
hash as unknown. Without a salt the hash differs on every run, so the
task reports a change each time; pass a fixed salt to avoid that.

Methods on values work as in Python, such as `s.split('-')`,
`m.items()` or `s.startswith('a')`. Methods that change a value in place,
such as `append` or `update`, are not available; collect values in a
namespace instead:

```jinja
{% set ns = namespace(items=[]) %}
{% for user in users %}{% set ns.items = ns.items + [user.name] %}{% endfor %}
```

`%` does not format text; use `'%02d' | format(value)`.

## Tests

minijinja's built-in tests are available, such as `defined`, `none`,
`string` and `number`. Ember adds these:

| Test | |
|---|---|
| `changed` | a registered result that changed something |
| `failed` | a registered result that failed |
| `skipped` | a registered result of a skipped task |
| `succeeded`, `success` | a registered result that did not fail |
| `search(pattern)` | the pattern matches anywhere in the text |
| `match(pattern)` | the pattern matches at the start of the text |
| `regex(pattern)` | like `search`, or like `match` with `match_type='match'` |

The regular expression tests take `ignorecase` and `multiline`.

```yaml
- systemd:
    name: app
    state: restarted
  when: config is changed or release.stdout is search('^v2\.')
```
