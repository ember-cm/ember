# copy

Writes a file to the host, from a file on the controller or from given text.
Use [`template`](template.md) to render the file first.

```yaml
- copy:
    src: app.service
    dest: /etc/systemd/system/app.service
    mode: "0644"

- copy:
    content: "{{ app_settings | to_nice_json }}\n"
    dest: /srv/app/settings.json
    owner: deploy
    mode: "0600"
    validate: python3 -m json.tool %s
```

`src` or `content` is required. A relative `src` is looked up in the role,
next to the task file and in the playbook's directory, in that order: first in
`files/`, then directly. Only single files of at most 900 KiB are copied;
copying directories, or files that are already on the host, is not supported
yet.

The file is only written when its checksum differs. It is written to a
temporary file next to `dest`, checked with `validate`, and then moved into
place. The directory of `dest` must exist, and `dest` cannot be a link.

<!-- ember:args copy -->
| Argument | Type | Default | |
|---|---|---|---|
| `dest` | path | required | the absolute path of the file to write, not a directory |
| `src` | path |  | the file on the controller to copy; a relative path is looked up in `files/` next to the role or task file, then in the playbook's directory; give `src` or `content` |
| `content` | text |  | the text to write, instead of `src` |
| `mode` | text |  | the permissions as quoted octal text, such as `'0644'`; an existing file keeps its mode and a new one gets `0644` when left out |
| `owner` | any |  | the owning user, as a name or a numeric id |
| `group` | any |  | the owning group, as a name or a numeric id |
| `force` | bool | `true` | replace an existing file whose content differs; with `false` only a missing file is written |
| `validate` | text |  | a command that checks the new file before it replaces the old one; `%s` becomes the path of the new file and it runs without a shell |
<!-- /ember -->

## Result

<!-- ember:result copy -->
| Field | Type | |
|---|---|---|
| `dest` | path | the path of the file |
| `checksum` | text | the SHA-256 checksum of the content |
| `size` | int | the size of the content in bytes |
<!-- /ember -->

With `--diff` the run shows the changes to the content, unless the content is
secret, the old file is larger than 256 KiB or it is not UTF-8 text. Check
mode shows the same diff without writing.
