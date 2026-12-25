# Ember

Ember is a configuration management tool in the style of Ansible, written in
Rust and built for speed. Playbooks, roles and inventories look familiar, but
Ember checks a whole run before it starts and then runs every host in
lockstep through one small agent per host.

```sh
ember check site.yml        # find problems before anything runs
ember run --check --diff site.yml
ember run site.yml
```

!!! warning
    Ember is at an early stage and has no releases yet.

## What is different

| | |
|---|---|
| Checked before the run | undefined variables, wrong module arguments, missing handlers and unknown hosts are errors before the first task |
| One agent per host | a static binary answers every task over one connection |
| Secrets in the playbook | `!encrypted` values, opened once per run, also with a hardware key |
| Packages | modules beyond the built-in ones come as WebAssembly packages that declare what they may do |
