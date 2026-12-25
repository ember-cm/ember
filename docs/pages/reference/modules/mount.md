# mount

Manages a file system entry in `/etc/fstab` and mounts or unmounts it.

```yaml
- mount:
    path: /srv/app/data
    src: UUID=0a1b2c3d-4e5f-6789-abcd-ef0123456789
    fstype: ext4
    opts: defaults,noatime
    state: mounted
  become: true

- mount:
    path: /mnt/old
    state: absent
  become: true
```

`state` is required. With `mounted`, a missing mount point is created as a
directory. When the file system is mounted already and its entry changed, it
is remounted with the new `opts`; a new `src` or `fstype` takes effect at the
next mount. With `unmounted` or `absent`, only `path` (and `fstab`) may be
given.

Entries are found by their mount point. The task needs `become: true`.

<!-- ember:args mount -->
| Argument | Type | Default | |
|---|---|---|---|
| `path` | path | required | the mount point, as an absolute path without spaces |
| `src` | text |  | the device or share, such as `UUID=…`, `/dev/sdb1` or `nfs.example.org:/export`; required when state is mounted or present |
| `fstype` | text |  | the file system type, such as `ext4` or `nfs`; required when state is mounted or present |
| `opts` | text | `defaults` | mount options, separated by commas |
| `dump` | int | `0` | the dump field of the entry |
| `passno` | int | `0` | the fsck pass number; 0 skips the check |
| `state` | `mounted`, `present`, `unmounted`, `absent` | required | `mounted` writes the entry and mounts it, `present` only writes the entry, `unmounted` unmounts and keeps the entry, `absent` unmounts and removes the entry |
| `fstab` | path | `/etc/fstab` | the file that holds the entries |
<!-- /ember -->

## Result

<!-- ember:result mount -->
| Field | Type | |
|---|---|---|
| `path` | path | the mount point |
| `fstab` | path | the file that holds the entries |
<!-- /ember -->

In check mode nothing is written or mounted, and later tasks see the mount
point directory as created.
