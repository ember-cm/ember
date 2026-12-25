# get_url

Downloads a file over http or https to the host. The host fetches the file
itself; nothing passes through the controller.

```yaml
- get_url:
    url: https://example.org/releases/app-1.4.2.tar.gz
    dest: /srv/app/app-1.4.2.tar.gz
    checksum: sha256:https://example.org/releases/SHA256SUMS
    owner: app
    mode: '0640'
```

When `dest` exists and there is no `checksum`, the file is left as it is
unless `force` is set. With `checksum`, the file is downloaded again only when
its sha256 differs, and a download that does not match fails the task. The
download goes to a temporary file first and replaces `dest` only when it is
complete.

A checksum file lists one `<sha256>  <name>` per line; the line whose name is
the file name at the end of `url` is used. It must come over https. A plain
http `url` needs `checksum`, and an https download may not be redirected to
plain http.

Certificates are always checked; trust a private CA with `ca_path`.

<!-- ember:args get_url -->
| Argument | Type | Default | |
|---|---|---|---|
| `url` | text | required | the http or https address to download |
| `dest` | path | required | the file to write, as an absolute path; its directory must exist |
| `checksum` | text |  | `sha256:<hex>`, or `sha256:` followed by the https URL of a checksum file |
| `force` | bool | `false` | download again when `dest` exists and no `checksum` is given |
| `mode` | text |  | the file mode in octal, quoted, such as `'0644'`; a new file gets `0644` |
| `owner` | any |  | the user to own the file, as a name or a number |
| `group` | any |  | the group to own the file, as a name or a number |
| `timeout` | int | `30` | seconds to wait for the server to connect and answer, from 1 to 3600 |
| `ca_path` | path |  | a PEM file of CA certificates to trust instead of the host's |
<!-- /ember -->

## Result

<!-- ember:result get_url -->
| Field | Type | |
|---|---|---|
| `dest` | path | the file written |
| `url` | text | the address downloaded, or `the secret URL` when it is a secret |
| `checksum` | text | the sha256 of the file, when it was downloaded or compared |
| `size` | int | the size of the file in bytes |
<!-- /ember -->

In check mode nothing is downloaded. A missing or different file is reported
as a change; with `force` and no `checksum`, an existing file cannot be
compared, so the task is reported as unknown.
