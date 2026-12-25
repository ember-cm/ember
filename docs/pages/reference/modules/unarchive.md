# unarchive

Unpacks a tar archive, plain or gzip-compressed, into a directory on the host.
The archive can be a file on the controller, a file on the host, or a URL.

```yaml
- file:
    path: /srv/app
    state: directory
- unarchive:
    src: https://example.org/releases/app-1.4.2.tar.gz
    checksum: sha256:https://example.org/releases/SHA256SUMS
    dest: /srv/app
    strip_components: 1
    owner: app
    group: app
```

A controller file is looked up like the `src` of [`copy`](copy.md): in the
role's `files` directory, beside the task file, then in the project's `files`
directory. The host keeps it in its cache until it has not been used for a
week, so an unchanged archive is not uploaded again. Set `remote_src: true`
for an archive that is already on the host, for example one fetched with
[`get_url`](get_url.md). A URL is downloaded by the host, with the same rules
as `get_url`.

Only entries that are missing or differ in content, mode or owner are written;
files that are not in the archive are left alone. The modes from the archive
are kept; change them afterwards with [`file`](file.md). `dest` must already
exist. Archives with absolute paths, `..`, links that point outside `dest`,
hard links or special files are refused.

<!-- ember:args unarchive -->
| Argument | Type | Default | |
|---|---|---|---|
| `src` | text | required | the archive: a file on the controller, a path on the host with `remote_src`, or an http or https URL |
| `dest` | path | required | the directory to unpack into, as an absolute path; it must exist |
| `remote_src` | bool | `false` | `src` is an absolute path on the host, not a file on the controller |
| `creates` | path |  | skip the task when this absolute path exists |
| `strip_components` | int | `0` | how many leading directories to drop from each entry, from 0 to 16 |
| `owner` | text |  | the user to own every unpacked entry, as a name or a quoted number |
| `group` | text |  | the group to own every unpacked entry, as a name or a quoted number |
| `checksum` | text |  | for a URL: `sha256:<hex>`, or `sha256:` followed by the https URL of a checksum file |
| `timeout` | int | `30` | for a URL: seconds to wait for the server to connect and answer, from 1 to 3600 |
| `ca_path` | path |  | for a URL: a PEM file of CA certificates to trust instead of the host's |
<!-- /ember -->

## Result

<!-- ember:result unarchive -->
| Field | Type | |
|---|---|---|
| `dest` | path | the directory unpacked into |
| `src` | text | the archive, as a URL or a path; `the secret URL` when it is a secret |
| `entries` | int | the number of entries in the archive, after `strip_components` |
| `unpacked` | int | the number of entries written, or that would be written in check mode |
<!-- /ember -->

In check mode the archive is still read, and downloaded or uploaded when
needed, to report which entries would be written; nothing is written to
`dest`.
