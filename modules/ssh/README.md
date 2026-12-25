# ssh

Ember modules for SSH: `ssh.known_host`. It keeps host keys in a
`known_hosts` file, so connections from the host, such as `git clone`, trust
the right server.

```yaml
# ember.yml
modules:
  ssh: {source: github.com/ember-cm/ember/ssh, version: 0.1.0}
```

## ssh.known_host

```yaml
- ssh.known_host:
    name: github.com
    key: ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl
  become: true
```

| Argument | Default | |
|---|---|---|
| `name` | required | the host, with a port as `[host]:2222` |
| `key` | required when present | a public key line, with or without the host in front, as `ssh-keyscan` prints it |
| `path` | `/etc/ssh/ssh_known_hosts` | the file; the system-wide one is trusted by every user |
| `hash_host` | `false` | write the host name hashed, as `HashKnownHosts` does |
| `state` | `present` | `present`, `absent` |

A new key of the same type replaces the old one. Hashed entries are
recognised whatever `hash_host` says. `absent` removes every key of the host.

## Capabilities

| | |
|---|---|
| read, write | `{path}` |
