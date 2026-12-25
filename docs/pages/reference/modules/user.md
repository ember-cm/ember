# user

Creates, changes and removes local user accounts with `useradd`, `usermod`
and `userdel`. Create the groups first with [`group`](group.md).

```yaml
- user:
    name: deploy
    groups: [sudo, app]
    append: true
    shell: /bin/bash
    password: "{{ deploy_password | password_hash('sha512') }}"
  become: true
```

Only the arguments that are given are compared and changed. Without `append`,
`groups` is the full list of supplementary groups: the user leaves the
others. The primary group never needs to be listed.

`password` takes a crypt hash, never the plain password, and the value must
be secret, for example rendered from an `!encrypted` variable, so the hash
stays out of logs. Reading `/etc/shadow` to compare it needs `become: true`,
like every change to an account.

<!-- ember:args user -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | text | required | the account name |
| `state` | `present`, `absent` | `present` | whether the account exists |
| `system` | bool | `false` | create a system account; only applies when the account is created |
| `uid` | int |  | the user id |
| `group` | text |  | the primary group, which must exist |
| `groups` | any |  | supplementary groups, as a list or as text separated by commas; they must exist, and without `append` the user leaves groups not listed |
| `append` | bool | `false` | add the user to `groups` and keep its other groups |
| `shell` | path |  | the login shell, as an absolute path |
| `home` | path |  | the home directory, as an absolute path; when it changes, existing files are not moved |
| `create_home` | bool | `true` | create the home directory when the account is created |
| `comment` | text |  | the full name or description of the account |
| `password` | text |  | the password as a crypt hash from a secret value, or `!` or `*` for no password login; set whenever it differs |
| `remove` | bool | `false` | with `state: absent`, remove the home directory and mail spool too |
<!-- /ember -->

## Result

<!-- ember:result user -->
| Field | Type | |
|---|---|---|
| `name` | text | the account name |
| `uid` | int | the user id |
| `home` | path | the home directory |
| `shell` | path | the login shell |
| `state` | text | `present` or `absent` |
<!-- /ember -->

In check mode nothing changes, and groups that do not exist yet are not an
error, since an earlier task may create them.
