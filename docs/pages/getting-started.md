# Getting started

## Building Ember

Ember has no releases yet. Build it from the repository; the agent is built
in a container, so Docker is needed:

```sh
git clone https://github.com/ember-cm/ember
cd ember
cargo build --release -p ember
lab/lab.sh agent release
```

`ember` looks for `ember-agent-<arch>` next to itself, or in the directory
that `EMBER_AGENT_DIR` names.

## A first project

```text
site/
├── ember.yml
├── inventory/
│   └── hosts.yml
└── site.yml
```

`ember init` writes `ember.yml`, which marks the project's root and holds its
id.

```yaml
# inventory/hosts.yml
all:
  hosts:
    web1.example.org:
    web2.example.org:
```

```yaml
# site.yml
- hosts: all
  become: true
  tasks:
    - apt:
        name: nginx
    - systemd:
        name: nginx
        state: started
        enabled: true
```

Check it, then run it:

```sh
ember check site.yml
ember run --check --diff site.yml
ember run site.yml
```

`ember check` connects to no host. It reads the inventory, the playbook and
the roles, and reports every problem it finds at once. `ember run --check`
connects and reports what would change without changing anything.

Hosts are reached with the `ssh` command, so `~/.ssh/config`, jump hosts and
agents work as usual.

## Editor support

Editors with the YAML language server, such as VS Code with the YAML
extension, complete keywords and module arguments from Ember's schemas and
mark unknown ones. Name the schema in the first line of a file:

```yaml
# yaml-language-server: $schema=https://raw.githubusercontent.com/ember-cm/ember/main/docs/pages/schema/playbook.json
```

Task files of roles use `schema/tasks.json` instead. Or map the files once
in the editor's settings, with the playbooks of your project, and declare
Ember's tags there too:

```json
{
  "yaml.schemas": {
    "https://raw.githubusercontent.com/ember-cm/ember/main/docs/pages/schema/playbook.json": ["site.yml", "playbooks/*.yml"],
    "https://raw.githubusercontent.com/ember-cm/ember/main/docs/pages/schema/tasks.json": "roles/*/{tasks,handlers}/*.yml"
  },
  "yaml.customTags": [
    "!append sequence", "!prepend sequence", "!unique sequence",
    "!replace mapping", "!replace sequence", "!delete scalar", "!delete mapping",
    "!encrypted scalar", "!merge_by:name sequence"
  ]
}
```

A `!merge_by` tag is declared once per key. The schemas only know the shape
of a file; `ember check` finds everything else.
