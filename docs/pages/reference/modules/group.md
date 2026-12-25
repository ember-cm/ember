# group

Creates, changes and removes local groups with `groupadd`, `groupmod` and
`groupdel`. Add users to groups with [`user`](user.md).

```yaml
- group:
    name: app
    gid: 2000
  become: true
```

A group that exists is only changed when `gid` is given and differs. The task
needs `become: true`.

<!-- ember:args group -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | text | required | the group name |
| `state` | `present`, `absent` | `present` | whether the group exists |
| `system` | bool | `false` | create a system group; only applies when the group is created |
| `gid` | int |  | the group id |
<!-- /ember -->

## Result

<!-- ember:result group -->
| Field | Type | |
|---|---|---|
| `name` | text | the group name |
| `gid` | int | the group id; null when the group does not exist |
| `state` | text | `present` or `absent` |
<!-- /ember -->
