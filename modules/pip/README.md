# pip

Ember modules for Python packages: `pip.package` installs, upgrades and
removes packages with pip, and `pip.virtualenv` creates a virtual
environment for them.

```yaml
# ember.yml
modules:
  pip: {source: github.com/ember-cm/ember/pip, version: 0.1.0}
```

## pip.virtualenv

```yaml
- pip.virtualenv:
    path: /srv/app/venv
  register: venv
```

<!-- ember:args virtualenv -->
| Argument | Type | Default | |
|---|---|---|---|
| `path` | path | required | the directory, such as `/srv/app/venv` |
| `python` | text | `python3` | the Python to create it with |
| `system_site_packages` | bool | `false` | let it see the packages of the Python it was made from |
<!-- /ember -->

<!-- ember:result virtualenv -->
| Field | Type | |
|---|---|---|
| `python` | text | the environment's `bin/python`, for `pip.package` |
<!-- /ember -->

An environment that has `bin/python` already is left alone. On Debian and
Ubuntu, creating one needs the `python3-venv` package.

<!-- ember:capabilities virtualenv -->
| | |
|---|---|
| read | `{path}/bin/python` |
| run | `{python} -m venv {path}` |
<!-- /ember -->

## pip.package

```yaml
- pip.package:
    name: [gunicorn, "django>=5,<6"]
    python: "{{ venv.python }}"
```

<!-- ember:args package -->
| Argument | Type | Default | |
|---|---|---|---|
| `name` | list of text |  | requirements such as `requests` or `django>=5,<6`; with `absent`, plain names |
| `requirements` | text |  | a requirements file on the host, instead of `name` |
| `state` | `present`, `latest`, `absent` | `present` | `present` installs what is missing, `latest` also upgrades, `absent` removes |
| `python` | text | `python3` | the Python that runs pip; for a virtualenv, its `bin/python` |
| `break_system_packages` | bool | `false` | install into a Python that the system's package manager owns |
<!-- /ember -->

pip decides what a requirement needs: the module asks it with
`pip install --dry-run` first, so check mode shows exactly what would be
installed, and nothing is reported when everything is in place. This needs
pip 22.2 or newer.

Debian 12, Ubuntu 23.04 and newer refuse to install into the system's
Python; use a virtualenv, or set `break_system_packages: true`.

<!-- ember:capabilities package -->
| | |
|---|---|
| run | `{python} -m pip` |
| run in check mode | `{python} -m pip list`, `{python} -m pip install --dry-run` |
<!-- /ember -->
