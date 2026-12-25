# ini_file

Sets or removes an option or a whole section in an INI file, keeping the rest
of the file as it is.

```yaml
- ini_file:
    path: /etc/app/app.ini
    section: database
    option: host
    value: db.example.org

- ini_file:
    path: /etc/app/app.ini
    section: legacy
    state: absent
```

A new option goes after the last line of its section that is not empty. A
missing section is added at the end of the file. Options are matched by name
at the start of a line; commented-out options are left alone. With
`state: absent` and a `value`, only lines with that value are removed.
Without `option`, `state: absent` removes the section with all its lines.

Unlike [`lineinfile`](lineinfile.md), `create` is true by default. The file
is written with `\n` line endings and a final newline.

<!-- ember:args ini_file -->
| Argument | Type | Default | |
|---|---|---|---|
| `path` | path | required | the absolute path of the file |
| `section` | text |  | the section name without brackets; options before the first section when left out |
| `option` | text |  | the option name; the whole section when left out |
| `value` | any |  | the value as text, a number or a bool; required when `option` is set and `state` is `present`, unless `allow_no_value` is true |
| `state` | `present`, `absent` | `present` | `present` sets the option or adds the section, `absent` removes it |
| `exclusive` | bool | `true` | remove other lines that set the same option in the section |
| `allow_no_value` | bool | `false` | allow an option without `value`, written as its bare name |
| `no_extra_spaces` | bool | `false` | write `option=value` instead of `option = value` |
| `create` | bool | `true` | create the file when it does not exist |
| `mode` | text |  | the permissions as quoted octal text, such as `'0644'` |
| `owner` | any |  | the owning user, as a name or a numeric id |
| `group` | any |  | the owning group, as a name or a numeric id |
<!-- /ember -->

## Result

<!-- ember:result ini_file -->
| Field | Type | |
|---|---|---|
| `path` | path | the path of the file |
<!-- /ember -->

In check mode a file that an earlier task would have written is not read and
the task is skipped.
