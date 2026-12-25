# git

Ember modules for git: `git.repo`. It clones a repository and keeps the
checkout at a branch, tag or commit.

```yaml
# ember.yml
modules:
  git: {source: github.com/ember-cm/ember/git, version: 0.1.0}
```

## git.repo

```yaml
- git.repo:
    repo: https://github.com/example/app.git
    dest: /srv/app
    version: main
  register: app
- command: /srv/app/migrate
  when: app.before != app.after
```

| Argument | Default | |
|---|---|---|
| `repo` | required | the URL or path to clone |
| `dest` | required | the checkout directory |
| `version` | the remote HEAD | a branch, a tag or a commit |
| `remote` | `origin` | the remote's name |
| `update` | `true` | `false` only clones and never moves an existing checkout |
| `force` | `false` | discard local changes to tracked files |
| `depth` | none | a shallow clone with this many commits |
| `recursive` | `false` | also check out submodules |

A branch is checked out as a local branch that follows the remote one; a tag
or a commit is checked out detached. The remote is asked with `git ls-remote`
first, so a checkout that is already current is not fetched. A different
`repo` for an existing checkout changes the remote's URL.

Private repositories over SSH use the host's ssh configuration and keys, and
`ssh.known_host` can add the server's key.

Result: `before` and `after`, the commits before and after the task, and
`remote_url_changed`.

## Capabilities

| | |
|---|---|
| read | `{dest}/.git/HEAD` |
| run | `git` |
| run in check mode | `git ls-remote`, `git -C {dest} rev-parse`, `git -C {dest} status`, `git -C {dest} remote get-url` |
