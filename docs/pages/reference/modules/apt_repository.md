# apt_repository

Adds or removes a one-line apt source, such as `deb https://… bookworm main`,
in a `.list` file under `/etc/apt/sources.list.d`. For the newer `.sources`
format, and to download the signing key as well, use
[`deb822_repository`](deb822_repository.md).

```yaml
- apt_repository:
    repo: "deb [signed-by=/etc/apt/keyrings/app.asc] https://apt.example.org/debian bookworm main"
    filename: app
  become: true
```

Lines are compared with their spaces normalized. When the line is in
`/etc/apt/sources.list` or another `.list` file already, nothing is written
and `path` names that file. With `state: absent` the line is removed from
every `.list` file, and the task's own file is deleted when nothing is left
in it.

When a file changed, the package lists are updated, unless `update_cache` is
false. PPA shortcuts are not supported: give the full `deb` line. The task
needs `become: true`.

<!-- ember:args apt_repository -->
| Argument | Type | Default | |
|---|---|---|---|
| `repo` | text | required | the source line, such as `deb [signed-by=/usr/share/keyrings/app.gpg] https://example.org/debian bookworm main` |
| `filename` | text |  | the file name in `/etc/apt/sources.list.d`, without `.list`; derived from the repository URL when left out |
| `state` | `present`, `absent` | `present` | `absent` removes the line from every source list file |
| `update_cache` | bool | `true` | update the package lists when a file changed |
| `mode` | text | `0644` | the mode of the file, in octal |
<!-- /ember -->

## Result

<!-- ember:result apt_repository -->
| Field | Type | |
|---|---|---|
| `repo` | text | the source line with its spaces normalized |
| `path` | path | the file that holds the line; another file when the line was found there already |
| `state` | text | `present` or `absent` |
| `cache_updated` | bool | whether the package lists were updated |
| `changed_files` | int | how many source list files were written or removed |
<!-- /ember -->

In check mode no file is written and the package lists are not updated.
