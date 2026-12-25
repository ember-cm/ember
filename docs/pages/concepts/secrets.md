# Secrets

Passwords and tokens can live in the project as `!encrypted` values, next
to the variables that use them:

```yaml
# group_vars/db.yml
db_user: app
db_password: !encrypted AXdVb3J...
```

Each value is encrypted with the project key. The project key is kept in
`ember.yml`, itself encrypted with [age](https://age-encryption.org) for
the people who may open it. `ember run` opens the project key once per
run, before it connects to any host.

## Setting up the project key

```sh
ember secrets init -r age1pq1...
```

`ember secrets init` makes a new project key, encrypts it for the given
recipients and writes a `secrets` section to `ember.yml`. Commit it.

```yaml
# ember.yml
id: 3f2b8c1e-7d4a-4c6b-9e1f-5a2d8b7c4e90
secrets:
  recipients:
    - age1pq1...
    - age1yubikey1...
  key: |
    -----BEGIN AGE ENCRYPTED FILE-----
    ...
    -----END AGE ENCRYPTED FILE-----
```

Give `-r` once per recipient. A recipient is one of:

| Recipient | Made with |
|---|---|
| a post-quantum age key, `age1pq1…` | `age-keygen -pq`, then `age-keygen -y` for the recipient |
| a plugin recipient, such as `age1yubikey1…` | `age-plugin-yubikey`, for a hardware key |

Plain X25519 age keys are refused.

`init` refuses to replace an existing key. Change who can open it with
`ember secrets recipients`:

```sh
ember secrets recipients                     # list the recipients
ember secrets recipients -r age1pq1... -r age1yubikey1...
```

With `-r`, the same project key is encrypted again for exactly these
recipients; include your own. The encrypted values stay as they are. The
rest of `ember.yml` is kept.

## Your identity

To open the project key, Ember reads your age identity from
`~/.config/ember/age/keys.txt` (`$XDG_CONFIG_HOME/ember/age/keys.txt` when
that is set), or from the file `EMBER_AGE_IDENTITY` names.

For a YubiKey, write the plugin identity there:

```sh
age-plugin-yubikey --identity > ~/.config/ember/age/keys.txt
```

Prompts of the plugin, such as for the PIN or a touch, appear on the
terminal.

## Encrypting values

`ember encrypt` reads a value and prints it encrypted, ready to paste:

```console
$ ember encrypt
value to encrypt:
!encrypted AXdVb3J...
```

The value is read from the terminal without echo, or from stdin when it is
piped; one trailing newline is removed. An empty value is refused.

`--env` encrypts environment variables instead, one line per variable:

```console
$ ember encrypt --env DB_PASSWORD,API_TOKEN
DB_PASSWORD: !encrypted AXdVb3J...
API_TOKEN: !encrypted AQx7Kp2...
```

A variable that is unset or empty is an error.

`ember encrypt` and `ember secrets` use the `ember.yml` of the current
directory or the nearest directory above it.

## Using encrypted values

`!encrypted` applies to single text values. It can be used in inventory
variables, `group_vars` and `host_vars`, role defaults and vars, play and
task vars, and task arguments. A long value may be wrapped over several
lines.

The decrypted text is used as it is: it is not a template, so a `{{` in a
password stays.

```yaml
- template:
    src: app.env.j2
    dest: /etc/app/env
    mode: "0600"
```

```jinja
DATABASE_URL=postgres://{{ db_user }}:{{ db_password }}@db1.example.org/app
```

## Checking

`ember check` does not open the project key. Encrypted values are
unknown values there, like results that only exist at run time. It still
reports an encrypted value in a project without `secrets`, and a value
that is not something `ember encrypt` wrote.

`ember check --unlock` opens the project key and checks with the
decrypted values too. Problems that depend on what a secret contains, such
as a value its module refuses, are only found this way. A secret on a
command line is found either way.

`ember run` opens the project key only when the playbook uses an
encrypted value, then checks everything again with the decrypted values
before it connects. A value encrypted with another project's key is an
error then.

## Keeping secrets out of the output

A value is secret when it is `!encrypted`, when it was read with
`env()`, or when it was made from another secret value. Secrets spread:
`{{ db_password | length }}`, a map holding a secret, and a variable whose
template uses one are all secret. A value that only sits next to a secret
in the same map is not.

Ember never prints a secret:

| Where | Shown as |
|---|---|
| `ember vars`, `ember explain` | `<secret>` |
| change lines of a task whose arguments hold a secret | `details hidden because they contain secrets` |
| `--diff` of a file whose content holds a secret | `content hidden because it contains secrets` |
| `debug` of a secret value | `hidden because it contains secrets` |
| loop item labels | `hidden` |

A task with `secret: true` hides everything it says:

```yaml
- command:
    argv: [/srv/app/bin/rotate-token]
  register: rotated
  secret: true
```

Its output, the reason it failed, its change lines and its diff are not
shown, and its registered result is secret.

## Command lines

Command lines and ssh arguments can be read by other users on the same
machine, so Ember refuses to put secrets there:

| Where | Instead |
|---|---|
| `command` with a secret in `cmd` or `argv` | pass it on `stdin` |
| `shell` with a secret in the script | pass it in `environment` and use it as `$NAME` |
| connection settings, such as `connection.user` | not possible: they cannot be secret |

```yaml
- shell: mysql --user=app --password="$DB_PASSWORD" app < /srv/app/schema.sql
  environment:
    DB_PASSWORD: "{{ db_password }}"
```
