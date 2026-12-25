# Command line

<!-- Generated from the command line definition; edit crates/ember/src/main.rs. -->

Options for every command:

| | |
|---|---|
| `-i`, `--inventory <INVENTORY>` | The inventory file, or a directory holding hosts.yml (default `inventory/hosts.yml`) |

## `ember vars`

Show the merged variables of a host.

```
ember vars [OPTIONS] --host <HOST>
```

| | |
|---|---|
| `--host <HOST>` | The host |
| `--playbook <PLAYBOOK>` | Include the variables of the play that runs on the host |
| `--play <PLAY>` | Name of the play, when several plays of the playbook run on the host |
| `--role <ROLE>` | Include the defaults and variables of this role of the play |
| `--render` | Render templates in the values; secrets stay hidden |

## `ember check`

Check a playbook against the inventory without touching any host.

```
ember check [OPTIONS] <PLAYBOOK>
```

| | |
|---|---|
| `<PLAYBOOK>` | The playbook to check |
| `-l`, `--limit <LIMIT>` | Only these hosts and groups, separated by commas |
| `-t`, `--tags <TAGS>` | Only tasks with one of these tags, separated by commas |
| `--skip-tags <SKIP_TAGS>` | Leave out tasks with one of these tags, separated by commas |
| `--start-at-task <NAME>` | Leave out the tasks before the first one with this name |
| `--unlock` | Open the project key and check with the decrypted values too |

## `ember run`

Check a playbook, then run it on its hosts.

```
ember run [OPTIONS] <PLAYBOOK>
```

| | |
|---|---|
| `<PLAYBOOK>` | The playbook to run |
| `-l`, `--limit <LIMIT>` | Only these hosts and groups, separated by commas |
| `-t`, `--tags <TAGS>` | Only tasks with one of these tags, separated by commas |
| `--skip-tags <SKIP_TAGS>` | Leave out tasks with one of these tags, separated by commas |
| `--start-at-task <NAME>` | Leave out the tasks before the first one with this name |
| `--check` | Read the hosts and report what would change, without changing anything |
| `--diff` | Show the content changes of files |
| `--confirm` | Check first, show what would change, and apply only after you confirm |
| `--step` | Ask before each task whether to run it |
| `-v`, `--verbose` | Show every task and item with its time and output (-v), and all of the output (-vv) |
| `--color <COLOR>` | When to color the output (default `auto`) |

## `ember init`

Start a project: write ember.yml with a new project id.

```
ember init [OPTIONS] [DIR]
```

| | |
|---|---|
| `<DIR>` | The project's root directory (default `.`) |

## `ember encrypt`

Encrypt a value read from the terminal or stdin and print it as an `!encrypted` value.

```
ember encrypt [OPTIONS]
```

| | |
|---|---|
| `--env <ENV>` | Encrypt these environment variables instead, each as a `NAME: !encrypted …` line |

## `ember secrets`

Set up the project key that encrypted values belong to, and choose who can open it.

### `ember secrets init`

Make a new project key and write it to ember.yml, encrypted for these recipients.

```
ember secrets init [OPTIONS] --recipient <RECIPIENTS>
```

| | |
|---|---|
| `-r`, `--recipient <RECIPIENTS>` | An age recipient: a post-quantum key such as `age1pq1…`, or one from age-plugin-yubikey |

### `ember secrets recipients`

Show who can open the project key, or encrypt it again for exactly these recipients.

```
ember secrets recipients [OPTIONS]
```

| | |
|---|---|
| `-r`, `--recipient <RECIPIENTS>` | An age recipient: a post-quantum key such as `age1pq1…`, or one from age-plugin-yubikey |

## `ember update`

Fetch the packages that ember.yml takes from a source, show what they may do, and pin them in ember.lock.

```
ember update [OPTIONS] [NAMES]...
```

| | |
|---|---|
| `<NAMES>` | Only these namespaces; all packages with a source when left out |

## `ember package`

Work on a package of modules.

### `ember package docs`

Fill the generated sections of a package's README.md from its module.yml.

```
ember package docs [OPTIONS] [DIR]
```

| | |
|---|---|
| `<DIR>` | The package directory, with module.yml and README.md (default `.`) |
| `--check` | Only report whether README.md is up to date, without writing it |

## `ember ping`

Connect to hosts, start the agent on each and run a command.

```
ember ping [OPTIONS] <HOSTS>...
```

| | |
|---|---|
| `<HOSTS>` | Hosts or groups |

## `ember explain`

Show a variable of a host and where each part of it comes from.

```
ember explain [OPTIONS] --host <HOST> <NAME>
```

| | |
|---|---|
| `<NAME>` | Variable name; use dots for nested values, such as app.port or users.0 |
| `--host <HOST>` | The host |
| `--playbook <PLAYBOOK>` | Include the variables of the play that runs on the host |
| `--play <PLAY>` | Name of the play, when several plays of the playbook run on the host |
| `--role <ROLE>` | Include the defaults and variables of this role of the play |

