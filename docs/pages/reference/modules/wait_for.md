# wait_for

Waits on the host until a port opens or closes, a file appears or goes away,
or some text shows up. Without `port` or `path`, it sleeps for `timeout`
seconds.

```yaml
- wait_for:
    port: 8080
    timeout: 60
- wait_for:
    path: /var/log/app/app.log
    search_regex: 'listening on port (\d+)'
  register: started
```

The checks run on the host, so the default `host`, 127.0.0.1, is the host
itself. Give `port` or `path`, not both. With `search_regex` and `port`,
Ember connects and reads what the service sends, such as a banner; with
`path`, it reads the file. `^` and `$` match at line breaks. `search_regex`
only works with `state: started` or `present`.

When `timeout` runs out, the task fails with `msg` or a message saying what
it waited for. The task never reports a change.

<!-- ember:args wait_for -->
| Argument | Type | Default | |
|---|---|---|---|
| `host` | text | `127.0.0.1` | the address to connect to with `port`, as seen from the host |
| `port` | int |  | a TCP port to wait for |
| `path` | path |  | an absolute path to wait for, instead of `port` |
| `state` | `started`, `stopped`, `present`, `absent` | `started` | `started` and `present` wait for the port to open or the path to exist; `stopped` and `absent` for the opposite |
| `search_regex` | text |  | a regular expression to wait for in what the port sends or in the file |
| `timeout` | int | `300` | seconds to wait before failing; without `port` and `path`, seconds to sleep |
| `delay` | int | `0` | seconds to wait before the first check |
| `sleep` | int | `1` | seconds between checks |
| `connect_timeout` | int | `5` | seconds to wait for one connection, and for `search_regex` to match on it |
| `msg` | text |  | the error message when the wait times out |
<!-- /ember -->

## Result

<!-- ember:result wait_for -->
| Field | Type | |
|---|---|---|
| `elapsed` | int | seconds spent waiting, not counting `delay` |
| `state` | text | `started` or `stopped` |
| `match_groups` | list of text | the groups captured by `search_regex` |
| `port` | int | the port waited for, with `port` |
| `path` | path | the path waited for, with `path` |
<!-- /ember -->

In check mode the condition is checked once, without waiting. When it does
not hold yet, or there is only a time to sleep, the task is reported as
unknown.
