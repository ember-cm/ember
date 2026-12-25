# meta

Ends the play, ends it for some hosts, or runs the handlers that were
notified. It runs on the controller and does not contact the hosts.

```yaml
- meta: end_host
  when: facts.os.codename == 'bookworm'
- meta: flush_handlers
```

The argument is one word:

| Action | |
|---|---|
| `end_play` | end the play for all hosts, when the task runs on any host |
| `end_host` | end the play for the hosts the task runs on |
| `flush_handlers` | run the handlers that were notified so far, instead of at the end of the play |
| `noop` | do nothing |

A host that is skipped by `when` is not ended. Handlers notified earlier do
not run for the hosts that ended. Later plays still run.
