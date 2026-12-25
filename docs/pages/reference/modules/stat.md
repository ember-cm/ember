# stat

Reads the type, owner, mode and size of a path on the host, without changing
anything. Register the result to use it in later tasks.

```yaml
- stat:
    path: /srv/app/current
  register: current

- command: /srv/app/current/bin/migrate
  when: current.stat.exists and current.stat.islnk
```

A missing path is not an error: `stat.exists` is false and the other fields
are left out. A link is described as a link unless `follow` is true.

<!-- ember:args stat -->
| Argument | Type | Default | |
|---|---|---|---|
| `path` | path | required | the absolute path to look at |
| `follow` | bool | `false` | follow a symbolic link and describe its target instead of the link |
| `get_checksum` | bool | `false` | add the SHA-256 checksum of a regular file |
| `checksum_algorithm` | `sha256` | `sha256` | the checksum algorithm |
<!-- /ember -->

## Result

<!-- ember:result stat -->
| Field | Type | |
|---|---|---|
| `stat` | map | what was found; only `exists` and `path` when the path does not exist |
<!-- /ember -->

In check mode the type, owner and mode include what earlier tasks would have
changed; the size, times and checksum come from the host as it is.
