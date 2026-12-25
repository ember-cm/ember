# uri

Sends an HTTP request from the host and fails the task when the status is
not one of `status_code`. Use [`get_url`](get_url.md) to save a file.

```yaml
- uri:
    url: https://example.org/api/deployments
    method: POST
    headers:
      Authorization: "Bearer {{ api_token }}"
    body_format: json
    body:
      version: "{{ app_version }}"
    status_code: [200, 201]
  register: deployment
- debug:
    var: deployment.json.id
```

An answer with a JSON content type is parsed into `json`. Redirects are
followed, up to 10. The body of the answer is read up to 8 MiB.

The task never reports a change; add `changed_when` when a request changes
something. Certificates are always checked; trust a private CA with
`ca_path`.

<!-- ember:args uri -->
| Argument | Type | Default | |
|---|---|---|---|
| `url` | text | required | the http or https address |
| `method` | `GET`, `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE`, `OPTIONS` | `GET` | the request method, in any case |
| `headers` | map of text |  | request headers by name |
| `body` | any |  | the request body: text, or data to encode with `body_format` |
| `body_format` | `raw`, `json`, `form-urlencoded` | `raw` | how `body` is sent; `json` and `form-urlencoded` also set `Content-Type` unless `headers` has one |
| `status_code` | any | `200` | a status, or a list of statuses, that count as success |
| `return_content` | bool | `false` | put the body of the answer in `content` |
| `timeout` | int | `30` | seconds to wait for the server to connect and answer, from 1 to 3600 |
| `unix_socket` | path |  | a Unix socket to send the request through; `url` must then start with `http://` |
| `ca_path` | path |  | a PEM file of CA certificates to trust instead of the host's |
<!-- /ember -->

## Result

<!-- ember:result uri -->
| Field | Type | |
|---|---|---|
| `status` | int | the HTTP status, or -1 when there was no answer |
| `url` | text | the address that answered, after redirects |
| `content_type` | text | the `Content-Type` of the answer |
| `content_length` | int | the size of the body in bytes |
| `json` | any | the body as data, when the answer is JSON |
| `content` | text | the body as text, with `return_content` or when the status is not expected |
<!-- /ember -->

In check mode only `GET`, `HEAD` and `OPTIONS` requests are sent; with another
method the task is reported as unknown.
