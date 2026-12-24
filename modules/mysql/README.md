# mysql

Ember modules for MySQL and Percona Server 8: `mysql.user` and `mysql.db`.
MariaDB servers are refused.

```yaml
# ember.yml
modules:
  mysql: {source: github.com/ember-cm/ember/mysql, version: 0.1.0}
```

## Logging in

Both modules take the same login arguments.

| Argument | Default | |
|---|---|---|
| `login_user` | `root` | |
| `login_password` | none | secret |
| `login_host` | `localhost` | `localhost` means the Unix socket, any other host TCP |
| `login_port` | `3306` | |
| `login_unix_socket` | `/run/mysqld/mysqld.sock` | |

Supported login plugins: `caching_sha2_password`, `mysql_native_password`,
`auth_socket`. The defaults log in as root over the socket, which works when
root uses `auth_socket` and the task runs with `become: true`.

TCP connections are not encrypted. When the server asks for the full
password, it is encrypted with the server's public key, which arrives over
the same connection: this keeps it from someone listening, not from someone
in the middle. Use TCP to servers on the same host or a private network.

## mysql.user

```yaml
- mysql.user:
    name: app
    password: "{{ app_db_password }}"
    priv: "app.*:ALL/metrics.*:SELECT"
```

| Argument | Default | |
|---|---|---|
| `name` | required | |
| `host` | `localhost` | the account's host part, such as `%` |
| `password` | none | secret |
| `plugin` | the server's default | such as `caching_sha2_password` or `auth_socket` |
| `update_password` | `always` | `on_create` sets the password only when the user is created |
| `priv` | none | `db.table:PRIV,PRIV/...`; when given, the user has exactly these grants |
| `state` | `present` | `present` or `absent` |

Result: `user`, `host`.

## mysql.db

```yaml
- mysql.db:
    name: app
    encoding: utf8mb4
    collation: utf8mb4_unicode_ci
```

| Argument | Default | |
|---|---|---|
| `name` | required | |
| `encoding` | the server's default | changed with `ALTER DATABASE` when it differs |
| `collation` | the server's default | the same |
| `state` | `present` | `present` or `absent`; `absent` drops the database |

Result: `db`.

## Capabilities

| | |
|---|---|
| connect | `{login_unix_socket}`, `{login_host}:{login_port}` |

## Check mode

Check mode logs in and reads the server's state, but changes nothing.

Both check mode and real runs report a change in these cases, even when
nothing differs:

- a password for a plugin other than `caching_sha2_password` and
  `mysql_native_password`, whose stored form cannot be compared;
- `*.*:ALL`, which the server lists as single privileges.
