# deb822_repository

Writes an apt source in the deb822 format to
`/etc/apt/sources.list.d/<filename>.sources`, and can download its signing
key. For one-line `.list` sources use [`apt_repository`](apt_repository.md).

```yaml
- deb822_repository:
    name: app
    uris: https://apt.example.org/debian
    suites: bookworm
    components: main
    signed_by: https://apt.example.org/key.asc
  become: true

- apt:
    name: app
    update_cache: true
  become: true
```

The whole file is written from the arguments, so any other content in it is
replaced. When `signed_by` is a URL, the key is downloaded on every run and
stored as `/etc/apt/keyrings/<filename>.asc`, or `.gpg` when it is not
ASCII-armored; the `.sources` file then points to it. A key block given
inline is embedded in the file.

The package lists are not updated: follow with [`apt`](apt.md) and
`update_cache: true`. The task needs `become: true`.

<!-- ember:args deb822_repository -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | text | required | the name of the repository, written as `X-Repolib-Name` |
| `filename` | text |  | the file name in `/etc/apt/sources.list.d`, without `.sources`; `name` with other characters than letters, digits, `_`, `-` and `.` replaced by `_` when left out |
| `signed_by` | text |  | the signing key: an https URL to download it from, an absolute path to a keyring on the host, or a PGP key block to embed |
| `state` | `present`, `absent` | `present` | `absent` removes the `.sources` file and a downloaded key |
| `mode` | text | `0644` | the mode of the `.sources` file, in octal |
| `types` | any | `deb` | `deb`, `deb-src` or a list of both |
| `uris` | any |  | a URI or a list of them; required when state is present |
| `suites` | any |  | a suite or a list of them; required when state is present |
| `components` | any |  | a component or a list of them; required when state is present, unless every suite is a path ending in `/` |
| `architectures` | any |  | an architecture or a list of them |
| `languages` | any |  | a language or a list of them |
| `targets` | any |  | a download target or a list of them |
| `pdiffs` | bool |  | written as `PDiffs` |
| `by_hash` | bool |  | written as `By-Hash` |
| `allow_insecure` | bool |  | written as `Allow-Insecure` |
| `allow_weak` | bool |  | written as `Allow-Weak` |
| `allow_downgrade_to_insecure` | bool |  | written as `Allow-Downgrade-To-Insecure` |
| `trusted` | bool |  | written as `Trusted` |
| `check_valid_until` | bool |  | written as `Check-Valid-Until` |
| `check_date` | bool |  | written as `Check-Date` |
| `enabled` | bool |  | written as `Enabled` |
| `date_max_future` | int |  | seconds, written as `Date-Max-Future` |
| `inrelease_path` | text |  | written as `InRelease-Path` |
<!-- /ember -->

## Result

<!-- ember:result deb822_repository -->
| Field | Type | |
|---|---|---|
| `dest` | path | the `.sources` file |
| `repo` | text | the content of the `.sources` file; empty when state is absent |
| `key_filename` | path | the downloaded key, when `signed_by` is a URL; null otherwise |
| `state` | text | `present` or `absent` |
<!-- /ember -->

In check mode nothing is written or downloaded. A key that is in place
already counts as unchanged.
