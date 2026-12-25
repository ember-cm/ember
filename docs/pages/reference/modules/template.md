# template

Renders a template on the controller and writes the result to the host. It
works like [`copy`](copy.md), with the template in place of `src`.

```yaml
- template:
    src: sudoers-deploy.j2
    dest: /etc/sudoers.d/deploy
    mode: "0440"
    validate: visudo -cf %s
```

A relative `src` is looked up in the role, next to the task file and in the
playbook's directory, in that order: first in `templates/`, then directly. The
template uses the same `{{ }}` syntax and variables as task arguments. The
newline after a block tag such as `{% if %}` is removed, and trailing
newlines of the template are kept. A template must be UTF-8 text and render
to at most 900 KiB.

The file is only written when the rendered content differs. A template that
uses a secret value makes the content secret, so it is not shown in a diff.

<!-- ember:args template -->
| Argument | Type | Default | |
|---|---|---|---|
| `dest` | path | required | the absolute path of the file to write, not a directory |
| `src` | path | required | the template on the controller; a relative path is looked up in `templates/` next to the role or task file, then in the playbook's directory |
| `mode` | text |  | the permissions as quoted octal text, such as `'0644'`; an existing file keeps its mode and a new one gets `0644` when left out |
| `owner` | any |  | the owning user, as a name or a numeric id |
| `group` | any |  | the owning group, as a name or a numeric id |
| `force` | bool | `true` | replace an existing file whose content differs; with `false` only a missing file is written |
| `validate` | text |  | a command that checks the new file before it replaces the old one; `%s` becomes the path of the new file and it runs without a shell |
<!-- /ember -->

## Result

<!-- ember:result template -->
| Field | Type | |
|---|---|---|
| `dest` | path | the path of the file |
| `checksum` | text | the SHA-256 checksum of the rendered content |
| `size` | int | the size of the rendered content in bytes |
<!-- /ember -->

With `--diff` the run shows the changes to the content, unless it is secret,
the old file is larger than 256 KiB or it is not UTF-8 text. Check mode shows
the same diff without writing.
