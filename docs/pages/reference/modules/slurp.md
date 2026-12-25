# slurp

Reads a file on the host and returns its content as base64. Decode it with
the `b64decode` filter.

```yaml
- slurp:
    src: /etc/app/token
  register: token

- debug:
    msg: "{{ token.content | b64decode }}"
```

The file can be at most 256 KiB. Use [`stat`](stat.md) to learn whether a
file exists first.

<!-- ember:args slurp -->
| Argument | Type | Default | |
|---|---|---|---|
| `src` | path |  | the absolute path of the file; `src` or `path` is required |
| `path` | path |  | another name for `src` |
<!-- /ember -->

## Result

<!-- ember:result slurp -->
| Field | Type | |
|---|---|---|
| `content` | text | the content, encoded as base64 |
| `encoding` | text | always `base64` |
| `source` | path | the path that was read |
<!-- /ember -->

In check mode, when the file does not exist yet but an earlier task would
create it, the task is skipped.
