# blockinfile

Keeps a block of lines between two marker lines in a text file. Use
[`lineinfile`](lineinfile.md) for a single line.

```yaml
- blockinfile:
    path: /etc/hosts
    block: |
      10.0.0.5 db.example.org db
      10.0.0.6 cache.example.org cache
```

This writes:

```
# BEGIN EMBER MANAGED BLOCK
10.0.0.5 db.example.org db
10.0.0.6 cache.example.org cache
# END EMBER MANAGED BLOCK
```

The markers find the block again on the next run, so the lines between them
are replaced as a whole. Give each block in a file its own `marker`, such as
`"# {mark} app hosts"`. The markers are compared as whole lines. A file with
the first marker but not the last one is an error, to be fixed by hand.

A new block goes at the end of the file, or at the start with
`insertbefore: BOF`. Placing it after or before a matching line is not
supported yet. The file is written with `\n` line endings and a final
newline.

<!-- ember:args blockinfile -->
| Argument | Type | Default | |
|---|---|---|---|
| `path` | path | required | the absolute path of the file |
| `block` | text |  | the lines to put between the markers; required when `state` is `present` |
| `marker` | text | `# {mark} EMBER MANAGED BLOCK` | the marker line; `{mark}` becomes `marker_begin` or `marker_end` |
| `marker_begin` | text | `BEGIN` | what `{mark}` becomes in the first marker |
| `marker_end` | text | `END` | what `{mark}` becomes in the last marker |
| `state` | `present`, `absent` | `present` | `present` adds or updates the block, `absent` removes it with its markers |
| `create` | bool | `false` | create the file when it does not exist |
| `insertafter` | `EOF` |  | add a new block at the end of the file, which is also what happens when neither this nor `insertbefore` is given |
| `insertbefore` | `BOF` |  | add a new block at the start of the file |
| `mode` | text |  | the permissions as quoted octal text, such as `'0644'` |
| `owner` | any |  | the owning user, as a name or a numeric id |
| `group` | any |  | the owning group, as a name or a numeric id |
<!-- /ember -->

## Result

<!-- ember:result blockinfile -->
| Field | Type | |
|---|---|---|
| `path` | path | the path of the file |
<!-- /ember -->

In check mode a file that an earlier task would have written is not read and
the task is skipped.
