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

| Argument | Default | |
|---|---|---|
| `project_src` | required | the project directory |
| `state` | `present` | `present` (up), `absent` (down), `stopped`, `restarted` |
| `services` | all | only these services |
| `pull` | `policy` | `always`, `missing`, `never`, `policy` |
| `build` | `policy` | `always`, `never`, `policy` |
| `recreate` | `auto` | `auto` recreates changed containers; `always`, `never` |
| `remove_orphans` | `false` | remove containers of services no longer in the project |
| `wait` | `false` | wait until the containers are running or healthy |
| `wait_timeout` | none | seconds; needs `wait: true` |
| `timeout` | none | seconds to wait for containers to stop |

Compose files and profiles come from the project directory: `compose.yaml`
and the other default names, or `COMPOSE_FILE` and `COMPOSE_PROFILES` in its
`.env` file.

```
# /srv/app/.env
COMPOSE_FILE=compose.yaml:compose.prod.yaml
COMPOSE_PROFILES=web
```

Result: `actions`, one entry per change, such as
`{action: recreate, kind: container, name: app-web-1}`.

```yaml
- command: /srv/app/migrate
  when: app.actions | selectattr('kind', 'equalto', 'container') | list | length > 0
```

## Capabilities

| | |
|---|---|
| read | `{project_src}/*` |
| run | `docker compose` |
| run in check mode | `docker compose --project-directory {project_src} config`, `docker compose --project-directory {project_src} ps`, `docker inspect`, `docker image inspect` |

## Check mode

Check mode compares each service's configuration hash and image with its
container, without asking Compose to plan. It cannot know:

- what `pull: always` and `build: always` would fetch or build: the task is
  unknown;
- the effect of a compose file or `.env` that an earlier task changes: the
  task is unknown;
- changes to files the compose file refers to, such as `env_file:` entries
  written by an earlier task: the task shows no change for them.
