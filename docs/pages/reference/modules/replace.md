# replace

Replaces every match of a regular expression in a text file. Use
[`lineinfile`](lineinfile.md) to manage whole lines.

```yaml
- replace:
    path: /etc/app/app.conf
    after: '^\[database\]'
    before: '^\['
    regexp: '^host\s*=.*$'
    replace: host = db.example.org
```

The expression runs over the whole file, so `^` and `$` match at the start
and end of each line and a match can span lines with `\n`. `\1` or
`\g<name>` in `replace` insert a group; `$` is taken literally. When `after`
or `before` does not match, nothing changes.

Regular expressions use Rust's regex syntax, without look-around. The file
must exist. `backup` and `validate` are not supported.

<!-- ember:args replace -->
| Argument | Type | Default | |
|---|---|---|---|
| `path` | path | required | the absolute path of the file, which must exist |
| `regexp` | text | required | the regular expression; `^` and `$` match at each line |
| `replace` | text |  | the replacement, with `\1` or `\g<name>` for groups; matches are removed when left out |
| `after` | text |  | a regular expression; only text after its first match is changed |
| `before` | text |  | a regular expression; only text before its match is changed: the first one after `after`, or the last one in the file |
| `mode` | text |  | the permissions as quoted octal text, such as `'0644'` |
| `owner` | any |  | the owning user, as a name or a numeric id |
| `group` | any |  | the owning group, as a name or a numeric id |
<!-- /ember -->

## Result

<!-- ember:result replace -->
| Field | Type | |
|---|---|---|
| `path` | path | the path of the file |
<!-- /ember -->

In check mode a file that an earlier task would have written is not read and
the task is skipped.
