# Built-in modules

<!-- Generated from docs/modules.yml. -->

These modules come with Ember and need no package.

| Module | |
|---|---|
| [`apt`](apt.md) | Installs, upgrades and removes Debian packages with apt-get. |
| [`apt_repository`](apt_repository.md) | Adds or removes a one-line apt source in /etc/apt/sources.list.d. |
| [`assert`](assert.md) | Fails the host when a condition is false. |
| [`authorized_key`](authorized_key.md) | Adds or removes SSH public keys in a user's authorized_keys file. |
| [`blockinfile`](blockinfile.md) | Keeps a block of lines between two marker lines in a text file. |
| [`command`](command.md) | Runs a program on the host, without a shell. |
| [`copy`](copy.md) | Writes a file from the controller or from given text to the host. |
| [`deb822_repository`](deb822_repository.md) | Writes or removes an apt source in the deb822 `.sources` format, with its signing key. |
| [`debug`](debug.md) | Shows a message or a value for each host. |
| [`fail`](fail.md) | Fails the host with a message. |
| [`file`](file.md) | Sets the type, owner, group and mode of a file, directory or link. |
| [`find`](find.md) | Lists files in directories on the host that match name patterns. |
| [`get_url`](get_url.md) | Downloads a file over http or https to the host. |
| [`group`](group.md) | Creates, changes and removes local groups. |
| [`hostname`](hostname.md) | Sets the host name, both in /etc/hostname and in the running kernel. |
| [`include_vars`](include_vars.md) | Sets variables for each host from a YAML file, on the controller. |
| [`ini_file`](ini_file.md) | Sets or removes an option or a section in an INI file. |
| [`lineinfile`](lineinfile.md) | Makes sure a line is in a text file, or is not. |
| [`meta`](meta.md) | Ends the play, ends it for a host, or runs notified handlers. |
| [`mount`](mount.md) | Manages a file system entry in /etc/fstab and mounts or unmounts it. |
| [`pause`](pause.md) | Waits for a number of seconds or minutes. |
| [`reboot`](reboot.md) | Reboots the host and waits until it is back. |
| [`replace`](replace.md) | Replaces every match of a regular expression in a text file. |
| [`set_fact`](set_fact.md) | Sets variables for each host, on the controller. |
| [`shell`](shell.md) | Runs a script with a shell on the host. |
| [`slurp`](slurp.md) | Reads a file from the host and returns its content as base64. |
| [`stat`](stat.md) | Reads the type, owner, mode and size of a path on the host. |
| [`sysctl`](sysctl.md) | Sets a kernel parameter in a sysctl file and in the running kernel. |
| [`systemd`](systemd.md) | Starts, stops, restarts and enables systemd units. |
| [`template`](template.md) | Renders a template on the controller and writes the result to the host. |
| [`timezone`](timezone.md) | Sets the system timezone. |
| [`unarchive`](unarchive.md) | Unpacks a tar archive into a directory on the host. |
| [`uri`](uri.md) | Sends an HTTP request from the host and checks the answer. |
| [`user`](user.md) | Creates, changes and removes local user accounts. |
| [`wait_for`](wait_for.md) | Waits on the host for a port, a file or some time. |
