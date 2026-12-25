# lineinfile

Makes sure a line is in a text file, or is not. Use
[`blockinfile`](blockinfile.md) for several lines and
[`replace`](replace.md) for matches inside lines.

```yaml
- lineinfile:
    path: /etc/ssh/sshd_config
    regexp: '^#?PasswordAuthentication\s'
    line: PasswordAuthentication no
  notify: reload ssh

- lineinfile:
    path: /etc/hosts
    line: 10.0.0.5 db.example.org db
```

With `regexp` or `search_string`, the last matching line is replaced by
`line`, or the first with `firstmatch`. When no line matches and `line` is
not in the file yet, it is added at the end, or after or before the line that
`insertafter` or `insertbefore` matches. Without `regexp` or
`search_string`, `line` is added when no line in the file equals it.

With `state: absent`, every line that matches `regexp` or `search_string` is
removed; without them, every line equal to `line`.

Regular expressions use Rust's regex syntax, without look-around, and match
anywhere in a line unless anchored with `^` or `$`. The file is written with
`\n` line endings and a final newline. `backup` and `validate` are not
supported.

<!-- ember:args lineinfile -->
| Argument | Type | Default | |
|---|---|---|---|
| `path` | path | required | the absolute path of the file |
| `line` | text |  | the line to write; required when `state` is `present` |
| `regexp` | text |  | a regular expression for the line to replace, or with `state: absent` the lines to remove |
| `search_string` | text |  | text the line to replace contains, instead of `regexp` |
| `state` | `present`, `absent` | `present` | `present` adds or replaces the line, `absent` removes every line that matches |
| `backrefs` | bool | `false` | expand `\1` or `\g<name>` in `line` from the groups of `regexp`, and change nothing when no line matches |
| `insertafter` | text |  | a regular expression for the line to add the new line after, or `EOF`; at the end of the file when nothing matches |
| `insertbefore` | text |  | a regular expression for the line to add the new line before, or `BOF` for the start of the file |
| `firstmatch` | bool | `false` | use the first line that matches `regexp`, `search_string`, `insertafter` or `insertbefore` instead of the last |
| `create` | bool | `false` | create the file when it does not exist |
| `mode` | text |  | the permissions as quoted octal text, such as `'0644'` |
| `owner` | any |  | the owning user, as a name or a numeric id |
| `group` | any |  | the owning group, as a name or a numeric id |
<!-- /ember -->

## Result

<!-- ember:result lineinfile -->
| Field | Type | |
|---|---|---|
| `path` | path | the path of the file |
<!-- /ember -->

In check mode a file that an earlier task would have written is not read and
the task is skipped.
