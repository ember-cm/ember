# file

Sets the type, owner, group and mode of a path on the host: creates
directories and links, touches or removes files. Use [`copy`](copy.md) or
[`template`](template.md) to write content.

```yaml
- file:
    path: /srv/app/releases
    state: directory
    owner: deploy
    group: deploy
    mode: "0755"

- file:
    path: /srv/app/current
    state: link
    src: releases/1.4.2
```

With the default `state: file` the file must exist already; use
`state: touch` to create an empty one. `state: touch` always counts as
changed, because it updates the times of the file. `state: directory` creates
missing parents too, with the same owner, group and mode. `state: absent`
removes a directory with everything in it.

A link needs `src`. A link at `path` that points elsewhere is replaced.
Without `force: true` the target must exist and a file at `path` is an error;
with it, a file or an empty directory at `path` is replaced. A directory with
contents is never replaced. `owner` and `group` apply to the link itself.
Hard links are not supported.

`mode` must be quoted octal text, such as `"0755"`: an unquoted `0755` would
be read as a number. Symbolic modes such as `u+x` are not supported.

<!-- ember:args file -->
| Argument | Type | Default | |
|---|---|---|---|
| `path` | path | required | the absolute path to manage |
| `state` | `file`, `directory`, `link`, `touch`, `absent` | `file` | `file` changes an existing file only, `directory` creates it with any missing parents, `link` makes a symbolic link, `touch` creates an empty file or updates its times, `absent` removes it and anything inside |
| `mode` | text |  | the permissions as quoted octal text, such as `'0644'`; not allowed for a link |
| `owner` | any |  | the owning user, as a name or a numeric id |
| `group` | any |  | the owning group, as a name or a numeric id |
| `src` | path |  | the path the link points to, absolute or relative to the link's directory; required when `state` is `link` |
| `force` | bool | `false` | with `state: link`, create the link when its target does not exist and replace a file or an empty directory at `path` |
<!-- /ember -->

## Result

<!-- ember:result file -->
| Field | Type | |
|---|---|---|
| `path` | path | the path |
| `state` | text | the state it is in now: `file`, `directory`, `link` or `absent`; `touch` reports `file` |
<!-- /ember -->

In check mode later tasks see the paths this task would create or remove.
