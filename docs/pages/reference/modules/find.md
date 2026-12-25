# find

Lists the entries in directories on the host whose names match glob patterns,
without changing anything.

```yaml
- find:
    paths: /etc/app/conf.d
    patterns: ["*.conf", "*.ini"]
    excludes: "*.dpkg-*"
  register: configs

- debug:
    msg: "{{ configs.files | map(attribute='path') | list }}"
```

Patterns match the file name, not the path, and are case-sensitive. They
support `*`, `?` and character classes such as `[a-z]` or `[!.]`. `excludes`
does not stop the search from going into a directory with `recurse`; names
that start with a dot are skipped, with their contents, unless `hidden` is
true.

<!-- ember:args find -->
| Argument | Type | Default | |
|---|---|---|---|
| `paths` | list of path | required | the absolute directories to search; one text with paths separated by commas works too |
| `patterns` | list of text |  | glob patterns for the file name, such as `*.conf`; a name has to match one of them; all names when left out; one text separated by commas works too |
| `excludes` | list of text |  | glob patterns for names to leave out; one text separated by commas works too |
| `file_type` | `file`, `directory`, `link`, `any` | `file` | the type of entry to list |
| `recurse` | bool | `false` | search subdirectories too, without following links |
| `hidden` | bool | `false` | include names that start with a dot and search hidden directories |
<!-- /ember -->

## Result

<!-- ember:result find -->
| Field | Type | |
|---|---|---|
| `files` | list of map | the matching entries, sorted by path |
| `matched` | int | the number of entries in `files` |
| `examined` | int | the number of entries looked at, hidden ones included |
<!-- /ember -->

In check mode, when a directory in `paths` does not exist yet but an earlier
task would create it, the task is skipped.
