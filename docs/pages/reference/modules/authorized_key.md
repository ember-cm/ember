# authorized_key

Adds or removes SSH public keys in `~/.ssh/authorized_keys` of a user. The
user must exist: create it with [`user`](user.md).

```yaml
- authorized_key:
    user: deploy
    key: |
      ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIExampleKeyOne alice@example.org
      ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIExampleKeyTwo bob@example.org
    exclusive: true
  become: true
```

Keys are matched by their type and key data. A key that is there with
another comment or other options is rewritten, and duplicates are removed.
Other lines in the file are kept, unless `exclusive` is true. `key` must hold
the keys themselves: fetch them with [`uri`](uri.md) first if they come from
a URL.

The file is owned by the user with mode 0600. Writing another user's file
needs `become: true`.

<!-- ember:args authorized_key -->
| Argument | Type | Default | |
|---|---|---|---|
| `user` | text | required | the account whose `~/.ssh/authorized_keys` is managed; it must exist |
| `key` | text | required | one or more public keys, one per line; blank lines and `#` comments are ignored |
| `key_options` | text |  | options to put before each key, such as `from="192.0.2.0/24"`; they replace options written in `key` |
| `state` | `present`, `absent` | `present` | `absent` removes the given keys |
| `exclusive` | bool | `false` | remove every key that is not in `key` |
| `manage_dir` | bool | `true` | create `~/.ssh` with mode 0700 when it is missing |
<!-- /ember -->

## Result

<!-- ember:result authorized_key -->
| Field | Type | |
|---|---|---|
| `user` | text | the account |
| `path` | path | the `authorized_keys` file |
<!-- /ember -->

In check mode a user that does not exist yet makes the result unknown instead
of failing the task.
