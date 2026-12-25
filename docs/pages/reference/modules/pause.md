# pause

Waits for a number of seconds or minutes. It runs on the controller and does
not contact the hosts.

```yaml
- pause:
    seconds: 30
```

Give `seconds` or `minutes`, not both; a number in quotes or from a template
works too. All the hosts of the play wait at the same time, so the play waits
once, not once for each host. It cannot ask for input yet.

In check mode `pause` does not wait, so `--confirm` waits only in the real run.

<!-- ember:args pause -->
| Argument | Type | Default | |
|---|---|---|---|
| `seconds` | int |  | how many seconds to wait, at most one day |
| `minutes` | int |  | how many minutes to wait, instead of `seconds`, at most one day |
<!-- /ember -->

## Result

<!-- ember:result pause -->
| Field | Type | |
|---|---|---|
| `elapsed` | int | the seconds waited |
<!-- /ember -->
