# mysql

Ember modules for MySQL and Percona Server 8: `mysql.user` and `mysql.db`.
MariaDB servers are refused.

```yaml
# ember.yml
modules:
  mysql: {source: github.com/ember-cm/ember/mysql, version: 0.1.0}
```

## Logging in

Both modules take the same `login_*` arguments. Supported login plugins:
`caching_sha2_password`, `mysql_native_password`, `auth_socket`. The defaults
log in as root over the socket, which works when root uses `auth_socket` and
the task runs with `become: true`.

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

<!-- ember:args user -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | text | required | the user name |
| `host` | text | `localhost` | the account's host part, such as `%` |
| `plugin` | text |  | the login plugin, such as `caching_sha2_password` or `auth_socket`; the server's default when left out |
| `password` | text, secret |  | the password |
| `update_password` | `always`, `on_create` | `always` | `on_create` sets the password only when the user is created |
| `priv` | text |  | `db.table:PRIV,PRIV/...`; when given, the user has exactly these grants |
| `state` | `present`, `absent` | `present` | whether the user exists |
| `login_user` | text | `root` | the user to log in as |
| `login_password` | text, secret |  | the password to log in with |
| `login_host` | text | `localhost` | `localhost` logs in over the Unix socket, any other host over TCP |
| `login_port` | int | `3306` | the TCP port |
| `login_unix_socket` | path | `/run/mysqld/mysqld.sock` | the Unix socket |
<!-- /ember -->

<!-- ember:result user -->
| Field | Type | |
|---|---|---|
| `user` | text | the user name |
| `host` | text | the account's host part |
<!-- /ember -->

## mysql.db

```yaml
- mysql.db:
    name: app
    encoding: utf8mb4
    collation: utf8mb4_unicode_ci
```

<!-- ember:args db -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | text | required | the database |
| `encoding` | text |  | the character set, changed with `ALTER DATABASE` when it differs; the server's default when left out |
| `collation` | text |  | the collation, changed like `encoding` |
| `state` | `present`, `absent` | `present` | `absent` drops the database |
| `login_user` | text | `root` | the user to log in as |
| `login_password` | text, secret |  | the password to log in with |
| `login_host` | text | `localhost` | `localhost` logs in over the Unix socket, any other host over TCP |
| `login_port` | int | `3306` | the TCP port |
| `login_unix_socket` | path | `/run/mysqld/mysqld.sock` | the Unix socket |
<!-- /ember -->

<!-- ember:result db -->
| Field | Type | |
|---|---|---|
| `db` | text | the database |
<!-- /ember -->

## Capabilities

<!-- ember:capabilities -->
| | |
|---|---|
| connect | `{login_unix_socket}`, `{login_host}:{login_port}` |
<!-- /ember -->

## Check mode

Check mode logs in and reads the server's state, but changes nothing.

Both check mode and real runs report a change in these cases, even when
nothing differs:

- a password for a plugin other than `caching_sha2_password` and
  `mysql_native_password`, whose stored form cannot be compared;
- `*.*:ALL`, which the server lists as single privileges.
