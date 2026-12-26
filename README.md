# Ember

A configuration management tool in the style of Ansible, written in Rust and built for speed.

Ember is at an early stage and not usable yet.

Documentation: <https://ember-cm.github.io/ember/>

## Packages

- [mysql](modules/mysql/README.md): MySQL and Percona Server users and databases
- [docker](modules/docker/README.md): Docker Compose projects
- [cron](modules/cron/README.md): cron jobs and variables
- [kernel](modules/kernel/README.md): kernel modules
- [locale](modules/locale/README.md): generated locales
- [debconf](modules/debconf/README.md): answers to package questions
- [ssh](modules/ssh/README.md): known host keys
- [git](modules/git/README.md): git checkouts
- [ufw](modules/ufw/README.md): firewall rules and defaults
- [pip](modules/pip/README.md): Python packages and virtualenvs
- [dnf](modules/dnf/README.md): RPM packages on Fedora, RHEL and their relatives
- [apk](modules/apk/README.md): Alpine packages
- [pacman](modules/pacman/README.md): Arch Linux packages
- [facts](modules/facts/README.md): services and installed packages

## Development

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo deny check
```

## License

Apache-2.0, see [LICENSE](LICENSE).
