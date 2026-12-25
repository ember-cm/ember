# Inventory

The inventory names the hosts, puts them in groups and gives them
variables. It is one YAML file, `inventory/hosts.yml` unless `-i` names
another file or a directory that holds `hosts.yml`.

```yaml
# inventory/hosts.yml
all:
  vars:
    app_user: deploy
  children:
    web:
      hosts:
        web1.example.org:
        web2.example.org:
          app_workers: 8
    db:
      hosts:
        db1.example.org:
          connection: {host: 10.0.0.5, user: admin}
```

## Groups and hosts

The file is a map of groups. Each group may have:

| Key | |
|---|---|
| `hosts` | a map of host names, each with a map of variables or nothing |
| `vars` | a map of variables for every host in the group |
| `children` | a map of groups inside this one, written the same way |

The group `all` always exists and holds every host. A group that is not
inside another group is a child of `all`, so `web:` and `db:` could also be
written at the top level of the file.

A host can be in several groups; list it under each. Its variables from
every place are merged. A group can appear in several places too, but
groups cannot contain each other in a circle.

Host and group names cannot be empty, `.`, `..` or contain `/`. Host ranges
such as `web[01:10]` are not supported; write each host.

There is no implicit `localhost` for plays. To run a play on the
controller, add a host with `connection: {type: local}`; see
[Connections](#connections). `delegate_to: localhost` needs no such host;
see [Playbooks](playbooks.md).

## group_vars and host_vars

Variables can also live in files next to the inventory file:

```text
inventory/
├── hosts.yml
├── group_vars/
│   ├── all.yml
│   └── web/
│       ├── main.yml
│       └── tls.yml
└── host_vars/
    └── db1.example.org.yml
```

For a group or host `name`, Ember reads `name.yml`, `name.yaml` or the
directory `name/`. Only one of them may exist. A directory is read with its
subdirectories, file by file in sorted order; files whose name starts with
`.` or ends in `~` are skipped, and any other file that does not end in
`.yml` or `.yaml` is an error. Each file must be a map of variables.

## Environments

To keep production, test and development apart, give each its own
inventory directory and pick one with `-i`:

```text
site/
├── ember.yml
├── group_vars/
│   └── all.yml
├── inventories/
│   ├── prod/
│   │   ├── hosts.yml
│   │   └── group_vars/
│   │       └── all.yml
│   └── dev/
│       └── hosts.yml
└── site.yml
```

```sh
ember -i inventories/prod run site.yml
ember -i inventories/dev check site.yml
```

`group_vars/` and `host_vars/` in the project directory, next to
`ember.yml`, hold values that every environment shares. They come below
the inventory's own files, so an environment changes a shared value by
setting it again. When the inventory file is in the project directory
itself, both are the same directories and are read once.

## Precedence

For each host, the layers are merged in this order; later ones win:

1. the project's `group_vars` files for each group, then its `host_vars`
   files; see [Environments](#environments)
2. for each group, its `vars` in the inventory, then its `group_vars` files
3. the host's variables in the inventory
4. its `host_vars` files

Groups come from `all` to the most nested; groups at the same depth by
name.

A group's depth is the length of the longest path from `all` to it. Maps are
merged key by key; see [Variables](variables.md) for how values merge and
what comes above the inventory.

`ember vars --host web1.example.org` shows the result, and `ember explain`
shows which file each part comes from.

## Patterns

A play's `hosts`, `--limit` and `ember ping` take patterns:

| Pattern | Matches |
|---|---|
| `all` | every host |
| `web` | the hosts of group `web` and of the groups inside it |
| `web1.example.org` | that host |
| `web*` | every group and host whose name matches; `*` is any text |
| `!db` | leaves out the hosts that `db` matches |
| `&staging` | keeps only the hosts that `staging` also matches |

In `hosts` and `--limit`, patterns are separated by `:` or `,`; `hosts`
can also be a list. `ember ping` takes each pattern as its own argument.

```yaml
- hosts: web:db:!db2.example.org
- hosts: [all, '!staging']
```

The hosts are those that any plain pattern matches, then narrowed by every
`&` pattern and reduced by every `!` pattern. When there are only `!`
patterns, they apply to every host. Hosts keep the order of the inventory.

A name that matches no group or host is an error, with the closest known
name as a hint. A play that matches no hosts is an error too. With
`--limit`, a play's hosts are those it matches and the limit matches; a
limit that matches no hosts at all is an error, and plays left without hosts
are skipped.

```sh
ember run site.yml --limit web1.example.org,db
```

## Connections

Hosts are reached with the `ssh` command, as the name in the inventory.
The variable `connection` changes that:

```yaml
# inventory/host_vars/db1.example.org.yml
connection:
  host: 10.0.0.5
  user: admin
  port: 2222
  ssh_options: [-o, ProxyJump=bastion.example.org]
```

| Setting | |
|---|---|
| `host` | the address to connect to; the inventory name when left out |
| `user` | the login user |
| `port` | the port, a number from 1 to 65535 |
| `ssh_options` | a list of extra arguments for `ssh` |
| `become` | how `become` switches users: `sudo` (the default), `doas` or `su` |
| `type` | `ssh` (the default), `local`, `docker` or `podman` |

`connection` is a variable like any other, so it can be set for a group,
merged from several layers and use templates. Its settings cannot be
secrets, because they become `ssh` arguments that other users can see in
the process list.

`type: local` runs on the controller as the current user, without `ssh`;
the other settings except `become` are errors with it.

```yaml
all:
  hosts:
    localhost:
      connection: {type: local}
```

`type: docker` and `type: podman` run in a container on the controller with
`docker exec` or `podman exec`. `host` names the container, the inventory
name when left out, and `user` is the user inside it; `port` and
`ssh_options` are errors with them.

```yaml
all:
  hosts:
    app:
      connection: {type: docker, host: app-1, become: su}
```

Settings from `~/.ssh/config` apply as usual: `ssh` reads them itself.

`become: true` runs a task as root, or as `become_user`, with `sudo -n`,
or with `doas -n` or `su` when `connection.become` says so. `become_method`
on a play, block or task picks another of the three for its tasks. Only switching
without a password works for now; for `su`, that means the connection's
user is root, as it often is in a container.
