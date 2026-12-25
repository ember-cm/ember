# docker

Ember modules for Docker: `docker.compose`. It runs the `docker compose`
command line on the host.

```yaml
# ember.yml
modules:
  docker: {source: github.com/ember-cm/ember/docker, version: 0.1.0}
```

## docker.compose

```yaml
- docker.compose:
    project_src: /srv/app
    pull: missing
    remove_orphans: true
    wait: true
  register: app
```

<!-- ember:args compose -->
| Argument | Type | Default | |
|---|---|---|---|
| `project_src` | path | required | the project directory |
| `state` | `present`, `absent`, `stopped`, `restarted` | `present` | `present` runs `up`, `absent` runs `down` |
| `services` | list of text |  | only these services; all when left out |
| `pull` | `always`, `missing`, `never`, `policy` | `policy` | when to pull images |
| `build` | `always`, `never`, `policy` | `policy` | when to build images |
| `recreate` | `auto`, `always`, `never` | `auto` | `auto` recreates containers whose configuration or image changed |
| `remove_orphans` | bool | `false` | remove containers of services no longer in the project |
| `wait` | bool | `false` | wait until the containers are running or healthy |
| `wait_timeout` | int |  | seconds to wait; needs `wait: true` |
| `timeout` | int |  | seconds to wait for containers to stop |
<!-- /ember -->

Compose files and profiles come from the project directory: `compose.yaml`
and the other default names, or `COMPOSE_FILE` and `COMPOSE_PROFILES` in its
`.env` file.

```
# /srv/app/.env
COMPOSE_FILE=compose.yaml:compose.prod.yaml
COMPOSE_PROFILES=web
```

<!-- ember:result compose -->
| Field | Type | |
|---|---|---|
| `actions` | list of map | one entry per change, such as `{action: recreate, kind: container, name: app-web-1}` |
<!-- /ember -->

```yaml
- command: /srv/app/migrate
  when: app.actions | selectattr('kind', 'equalto', 'container') | list | length > 0
```

## Capabilities

<!-- ember:capabilities -->
| | |
|---|---|
| read | `{project_src}/*` |
| run | `docker compose` |
| run in check mode | `docker compose --project-directory {project_src} config`, `docker compose --project-directory {project_src} ps`, `docker inspect`, `docker image inspect` |
<!-- /ember -->

## Check mode

Check mode compares each service's configuration hash and image with its
container, without asking Compose to plan. It cannot know:

- what `pull: always` and `build: always` would fetch or build: the task is
  unknown;
- the effect of a compose file or `.env` that an earlier task changes: the
  task is unknown;
- changes to files the compose file refers to, such as `env_file:` entries
  written by an earlier task: the task shows no change for them.
