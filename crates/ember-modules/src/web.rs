use ember_protocol::Text;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use ember_model::{Error, Node, Value};
use ember_protocol::Data;
use serde::{Deserialize, Serialize};

use crate::args::{fields, secret, text};
use crate::http::{ANSWER_LIMIT, Answer, Client, https, no_roots_hint};
use crate::{Outcome, map};

pub const NAME: &str = "uri";
pub const ARGUMENTS: &[&str] = &[
    "url",
    "method",
    "headers",
    "body",
    "body_format",
    "status_code",
    "return_content",
    "timeout",
    "unix_socket",
    "ca_path",
];
const METHODS: &[&str] = &["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];
const READING: &[&str] = &["GET", "HEAD", "OPTIONS"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub status_code: Vec<u16>,
    pub return_content: bool,
    pub timeout: u64,
    pub unix_socket: Option<String>,
    pub ca_path: Option<String>,
    pub secret: bool,
}

impl Args {
    fn shown(&self) -> String {
        if self.secret {
            "the secret URL".to_owned()
        } else {
            self.url.clone()
        }
    }
}

fn flag(node: &Node, key: &str) -> Result<bool, Error> {
    match node.value {
        Value::Bool(flag) => Ok(flag),
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{key}` must be true or false"),
        )),
    }
}

fn status(node: &Node) -> Result<u16, Error> {
    match node.value {
        Value::Int(code) if (100..=599).contains(&code) => Ok(u16::try_from(code).unwrap_or(200)),
        _ => Err(Error::new(
            node.origin.clone(),
            "`status_code` must be an HTTP status from 100 to 599, or a list of them",
        )),
    }
}

fn json(node: &Node) -> serde_json::Value {
    match &node.value {
        Value::Null => serde_json::Value::Null,
        Value::Bool(flag) => serde_json::Value::Bool(*flag),
        Value::Int(number) => serde_json::Value::from(*number),
        Value::Float(number) => serde_json::Value::from(*number),
        Value::Str(text) => serde_json::Value::String(text.clone()),
        Value::List(items) => serde_json::Value::Array(items.iter().map(json).collect()),
        Value::Map(entries) => serde_json::Value::Object(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), json(value)))
                .collect(),
        ),
    }
}

fn form(node: &Node) -> Result<String, Error> {
    let Value::Map(entries) = &node.value else {
        return Err(Error::new(
            node.origin.clone(),
            "with `body_format: form-urlencoded`, `body` must be a map",
        ));
    };
    let mut parts = Vec::new();
    for (key, value) in entries {
        let value = match &value.value {
            Value::Str(text) => text.clone(),
            Value::Int(number) => number.to_string(),
            Value::Float(number) => number.to_string(),
            Value::Bool(flag) => flag.to_string(),
            _ => {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("the form value `{key}` must be text"),
                ));
            }
        };
        parts.push(format!("{}={}", encode(key), encode(&value)));
    }
    Ok(parts.join("&"))
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            b' ' => "+".to_owned(),
            other => format!("%{other:02X}"),
        })
        .collect()
}

pub fn from_node(node: &Node) -> Result<Args, Error> {
    if let Value::Map(entries) = &node.value {
        for (key, hint) in [
            (
                "validate_certs",
                "trust a private CA with `ca_path` instead",
            ),
            ("url_username", "send an `Authorization` header instead"),
            ("url_password", "send an `Authorization` header instead"),
            ("force_basic_auth", "send an `Authorization` header instead"),
            ("dest", "download files with `get_url`"),
            ("src", "send the content as `body`"),
            ("creates", "add a `when` condition instead"),
            ("removes", "add a `when` condition instead"),
            ("follow_redirects", "redirects are followed, up to 10"),
        ] {
            if let Some(value) = entries.get(key) {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("`{NAME}` has no argument `{key}`"),
                )
                .hint(hint));
            }
        }
    }
    let entries = fields(NAME, node, ARGUMENTS)?;
    let url_node = entries
        .get("url")
        .ok_or_else(|| Error::new(node.origin.clone(), format!("`{NAME}` needs `url`")))?;
    let url = crate::fetch::url(url_node, "url")?;
    let method = match entries.get("method") {
        None => "GET".to_owned(),
        Some(value) => {
            let method = text(value, "method")?.to_ascii_uppercase();
            if !METHODS.contains(&method.as_str()) {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("`method` cannot be `{method}`"),
                )
                .hint(format!("it is one of {}", METHODS.join(", "))));
            }
            method
        }
    };
    let mut headers = Vec::new();
    if let Some(value) = entries.get("headers") {
        let Value::Map(found) = &value.value else {
            return Err(Error::new(
                value.origin.clone(),
                "`headers` must be a map of names and values",
            ));
        };
        for (name, header) in found {
            let valid = !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte));
            if !valid {
                return Err(Error::new(
                    header.origin.clone(),
                    format!("`{name}` is not a header name"),
                ));
            }
            let content = match &header.value {
                Value::Int(number) => number.to_string(),
                _ => text(header, name)?,
            };
            if content.contains(['\r', '\n']) {
                return Err(Error::new(
                    header.origin.clone(),
                    format!("the header `{name}` cannot contain a line break"),
                ));
            }
            headers.push((name.clone(), content));
        }
    }
    let has = |name: &str| {
        headers
            .iter()
            .any(|(found, _)| found.eq_ignore_ascii_case(name))
    };
    let format = match entries.get("body_format") {
        None => "raw".to_owned(),
        Some(value) => {
            let format = text(value, "body_format")?;
            if !["raw", "json", "form-urlencoded"].contains(&format.as_str()) {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("`body_format` cannot be `{format}`"),
                )
                .hint("it is one of raw, json, form-urlencoded"));
            }
            format
        }
    };
    let body = match entries.get("body") {
        None => None,
        Some(value) => {
            let (bytes, kind) = match format.as_str() {
                "json" => (
                    serde_json::to_vec(&json(value))
                        .map_err(|error| Error::new(value.origin.clone(), error.to_string()))?,
                    "application/json",
                ),
                "form-urlencoded" => (
                    form(value)?.into_bytes(),
                    "application/x-www-form-urlencoded",
                ),
                _ => match &value.value {
                    Value::Str(content) => (content.clone().into_bytes(), ""),
                    _ => {
                        return Err(Error::new(
                            value.origin.clone(),
                            "`body` must be text; set `body_format: json` to send data as JSON",
                        ));
                    }
                },
            };
            if !kind.is_empty() && !has("content-type") {
                headers.push(("Content-Type".to_owned(), kind.to_owned()));
            }
            Some(bytes)
        }
    };
    if body.is_some()
        && ["GET", "HEAD"].contains(&method.as_str())
        && let Some(value) = entries.get("body")
    {
        return Err(Error::new(
            value.origin.clone(),
            format!("a {method} request carries no `body`"),
        )
        .hint("set `method: POST` or another method that sends a body"));
    }
    let status_code = match entries.get("status_code") {
        None => vec![200],
        Some(value) => match &value.value {
            Value::List(items) => items.iter().map(status).collect::<Result<_, _>>()?,
            _ => vec![status(value)?],
        },
    };
    let timeout = match entries.get("timeout") {
        None => 30,
        Some(value) => match value.value {
            Value::Int(seconds) if (1..=3600).contains(&seconds) => seconds.unsigned_abs(),
            _ => {
                return Err(Error::new(
                    value.origin.clone(),
                    "`timeout` must be a number of seconds from 1 to 3600",
                ));
            }
        },
    };
    let unix_socket = match entries.get("unix_socket") {
        None => None,
        Some(value) => {
            let path = text(value, "unix_socket")?;
            if !path.starts_with('/') {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("`unix_socket` must be an absolute path, not `{path}`"),
                ));
            }
            if !url.starts_with("http://") {
                return Err(Error::new(
                    url_node.origin.clone(),
                    "with `unix_socket`, `url` must start with http://",
                ));
            }
            Some(path)
        }
    };
    let ca_path = entries
        .get("ca_path")
        .map(|value| text(value, "ca_path"))
        .transpose()?;
    Ok(Args {
        url,
        method,
        headers,
        body,
        status_code,
        return_content: entries
            .get("return_content")
            .map(|value| flag(value, "return_content"))
            .transpose()?
            .unwrap_or(false),
        timeout,
        unix_socket,
        ca_path,
        secret: secret(url_node),
    })
}

pub fn run(args: &Args, check: bool) -> Result<Outcome, String> {
    let shown = args.shown();
    if check && !READING.contains(&args.method.as_str()) {
        return Ok(Outcome::unknown(
            Text::new()
                .plain("check mode does not send ")
                .name(&args.method)
                .plain(" to ")
                .path(&shown),
        ));
    }
    let answer = match &args.unix_socket {
        Some(socket) => over_socket(args, socket, &shown),
        None => Client::answering(args.timeout, args.ca_path.as_deref(), https(&args.url))
            .and_then(|client| {
                client.send(
                    &args.method,
                    &args.url,
                    &args.headers,
                    args.body.as_deref(),
                    &shown,
                )
            })
            .map_err(|error| no_roots_hint(&error, args.ca_path.as_deref())),
    };
    let answer = match answer {
        Ok(answer) => answer,
        Err(message) => {
            return Ok(Outcome {
                changed: false,
                failed: true,
                skipped: None,
                changes: Vec::new(),
                data: map(vec![
                    ("status", Data::Int(-1)),
                    ("url", Data::Str(shown)),
                    ("msg", Data::Str(message)),
                ]),
            });
        }
    };
    let content_type = answer
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map(|(_, value)| value.clone())
        .unwrap_or_default();
    let expected = args.status_code.contains(&answer.status);
    let mut entries = vec![
        ("status", Data::Int(i64::from(answer.status))),
        (
            "url",
            Data::Str(if args.secret {
                shown.clone()
            } else {
                answer.url.clone()
            }),
        ),
        ("content_type", Data::Str(content_type.clone())),
        (
            "content_length",
            Data::Int(i64::try_from(answer.body.len()).unwrap_or(i64::MAX)),
        ),
    ];
    let media = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if (media == "application/json" || media.ends_with("+json"))
        && let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&answer.body)
    {
        entries.push(("json", data(&parsed)));
    }
    if args.return_content || !expected {
        entries.push((
            "content",
            Data::Str(String::from_utf8_lossy(&answer.body).into_owned()),
        ));
    }
    if !expected {
        let wanted: Vec<String> = args.status_code.iter().map(ToString::to_string).collect();
        entries.push((
            "msg",
            Data::Str(format!(
                "{shown} answered with status {}, expected {}",
                answer.status,
                wanted.join(" or ")
            )),
        ));
    }
    Ok(Outcome {
        changed: false,
        failed: !expected,
        skipped: None,
        changes: Vec::new(),
        data: map(entries),
    })
}

fn data(value: &serde_json::Value) -> Data {
    match value {
        serde_json::Value::Null => Data::Null,
        serde_json::Value::Bool(flag) => Data::Bool(*flag),
        serde_json::Value::Number(number) => number
            .as_i64()
            .map_or_else(|| Data::Float(number.as_f64().unwrap_or(0.0)), Data::Int),
        serde_json::Value::String(text) => Data::Str(text.clone()),
        serde_json::Value::Array(items) => Data::List(items.iter().map(data).collect()),
        serde_json::Value::Object(entries) => Data::Map(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), data(value)))
                .collect(),
        ),
    }
}

fn over_socket(args: &Args, socket: &str, shown: &str) -> Result<Answer, String> {
    let rest = args.url.strip_prefix("http://").unwrap_or(&args.url);
    let (host, path) = match rest.find('/') {
        Some(at) => (
            rest.get(..at).unwrap_or_default(),
            rest.get(at..).unwrap_or("/"),
        ),
        None => (rest, "/"),
    };
    exchange(
        &Exchange {
            socket,
            method: &args.method,
            host,
            path,
            headers: &args.headers,
            body: args.body.as_deref(),
            timeout: args.timeout,
        },
        &args.url,
        shown,
    )
}

pub(crate) struct Exchange<'a> {
    pub(crate) socket: &'a str,
    pub(crate) method: &'a str,
    pub(crate) host: &'a str,
    pub(crate) path: &'a str,
    pub(crate) headers: &'a [(String, String)],
    pub(crate) body: Option<&'a [u8]>,
    pub(crate) timeout: u64,
}

pub(crate) fn exchange(exchange: &Exchange<'_>, url: &str, shown: &str) -> Result<Answer, String> {
    let Exchange {
        socket,
        method,
        host,
        path,
        headers,
        body,
        timeout,
    } = *exchange;
    let failed = |error: std::io::Error| format!("cannot reach {shown} through {socket}: {error}");
    let mut stream = UnixStream::connect(socket).map_err(failed)?;
    let limit = Some(Duration::from_secs(timeout));
    stream.set_read_timeout(limit).map_err(failed)?;
    stream.set_write_timeout(limit).map_err(failed)?;
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nUser-Agent: ember/{}\r\n",
        env!("CARGO_PKG_VERSION")
    );
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    if let Some(body) = body {
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).map_err(failed)?;
    if let Some(body) = body {
        stream.write_all(body).map_err(failed)?;
    }
    let mut raw = Vec::new();
    stream
        .take(ANSWER_LIMIT + 64 * 1024)
        .read_to_end(&mut raw)
        .map_err(failed)?;
    parse_answer(&raw, url, method == "HEAD")
        .ok_or_else(|| format!("{shown} sent an answer that is not HTTP"))
}

fn parse_answer(raw: &[u8], url: &str, head: bool) -> Option<Answer> {
    let end = raw.windows(4).position(|window| window == b"\r\n\r\n")?;
    let head_text = std::str::from_utf8(raw.get(..end)?).ok()?;
    let mut lines = head_text.split("\r\n");
    let status = lines
        .next()?
        .strip_prefix("HTTP/1.")?
        .get(2..)?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .collect();
    let rest = raw.get(end + 4..)?;
    let header = |wanted: &str| {
        headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
            .map(|(_, value)| value.as_str())
    };
    let body = if head {
        Vec::new()
    } else if header("transfer-encoding").is_some_and(|value| value.eq_ignore_ascii_case("chunked"))
    {
        dechunk(rest)?
    } else if let Some(length) = header("content-length") {
        rest.get(..length.parse::<usize>().ok()?)?.to_vec()
    } else {
        rest.to_vec()
    };
    Some(Answer {
        status,
        headers,
        body,
        url: url.to_owned(),
    })
}

fn dechunk(mut rest: &[u8]) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let line_end = rest.windows(2).position(|window| window == b"\r\n")?;
        let size_text = std::str::from_utf8(rest.get(..line_end)?).ok()?;
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        rest = rest.get(line_end + 2..)?;
        if size == 0 {
            return Some(body);
        }
        body.extend_from_slice(rest.get(..size)?);
        rest = rest.get(size + 2..)?;
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use ember_protocol::Data;

    use super::{Args, dechunk, from_node, parse_answer, run};

    fn parse(yaml: &str) -> Result<Args, String> {
        from_node(&ember_yaml::load(yaml, "t.yml").unwrap()).map_err(|error| error.to_string())
    }

    fn field<'a>(data: &'a Data, key: &str) -> Option<&'a Data> {
        let Data::Map(entries) = data else {
            return None;
        };
        entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    #[test]
    fn reads_arguments() {
        let args = parse(
            "url: http://127.0.0.1:7700/keys\nmethod: post\nheaders:\n  Authorization: Bearer x\nbody_format: json\nbody:\n  name: metrics\n  actions: [metrics.get]\n  expiresAt: null\nstatus_code: [200, 201]\n",
        )
        .unwrap();
        assert_eq!(args.method, "POST");
        assert_eq!(args.status_code, [200, 201]);
        assert_eq!(
            args.body.as_deref(),
            Some(br#"{"name":"metrics","actions":["metrics.get"],"expiresAt":null}"#.as_slice())
        );
        assert!(
            args.headers
                .contains(&("Content-Type".to_owned(), "application/json".to_owned()))
        );
        let form = parse(
            "url: https://x.org\nmethod: POST\nbody_format: form-urlencoded\nbody:\n  a b: c&d\n",
        )
        .unwrap();
        assert_eq!(form.body.as_deref(), Some(b"a+b=c%26d".as_slice()));
        for (yaml, message) in [
            ("url: ftp://x.org\n", "must be an http or https address"),
            ("url: https://x.org\nmethod: FETCH\n", "cannot be `FETCH`"),
            (
                "url: https://x.org\nbody: hi\n",
                "a GET request carries no `body`",
            ),
            (
                "url: https://x.org\nvalidate_certs: false\n",
                "has no argument `validate_certs`",
            ),
            (
                "url: https://x.org\nunix_socket: /run/x.sock\n",
                "must start with http://",
            ),
            ("url: https://x.org\nstatus_code: 999\n", "from 100 to 599"),
            (
                "url: https://x.org\nheaders:\n  X: \"a\\nb\"\n",
                "cannot contain a line break",
            ),
            (
                "url: https://x.org\nmethod: POST\nbody: {a: 1}\n",
                "set `body_format: json`",
            ),
        ] {
            let error = parse(yaml).unwrap_err();
            assert!(error.contains(message), "{yaml}: {error}");
        }
    }

    #[test]
    fn answers_are_parsed_with_and_without_chunks() {
        let plain = parse_answer(
            b"HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}extra",
            "http://x/",
            false,
        )
        .unwrap();
        assert_eq!(
            (plain.status, plain.body.as_slice()),
            (201, b"{}".as_slice())
        );
        assert_eq!(
            dechunk(b"4\r\nWiki\r\n5;x=1\r\npedia\r\n0\r\n\r\n").unwrap(),
            b"Wikipedia"
        );
        assert!(parse_answer(b"garbage", "http://x/", false).is_none());
    }

    #[test]
    fn talks_over_a_unix_socket() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("pages.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let read = stream.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..read]).into_owned();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\nb\r\n{\"ok\":true}\r\n0\r\n\r\n")
                .unwrap();
            request
        });
        let args = parse(&format!(
            "url: http://example.org/health?x=1\nunix_socket: {}\n",
            socket.display()
        ))
        .unwrap();
        let outcome = run(&args, true).unwrap();
        let request = server.join().unwrap();
        assert!(
            request.starts_with("GET /health?x=1 HTTP/1.1\r\nHost: example.org\r\n"),
            "{request}"
        );
        assert!(!outcome.failed);
        assert_eq!(field(&outcome.data, "status"), Some(&Data::Int(200)));
        assert_eq!(
            field(&outcome.data, "json"),
            Some(&Data::Map(vec![("ok".to_owned(), Data::Bool(true))]))
        );
    }

    #[test]
    fn statuses_decide_and_writes_wait_in_check_mode() {
        let server = crate::fetch::tests::serve(vec![("/missing", 404, b"nope", None)], false);
        let args = parse(&format!("url: {}/missing\n", server.base)).unwrap();
        let outcome = run(&args, false).unwrap();
        assert!(outcome.failed);
        assert_eq!(field(&outcome.data, "status"), Some(&Data::Int(404)));
        assert_eq!(
            field(&outcome.data, "content"),
            Some(&Data::Str("nope".to_owned()))
        );
        let accepted = parse(&format!(
            "url: {}/missing\nstatus_code: [200, 404]\n",
            server.base
        ))
        .unwrap();
        assert!(!run(&accepted, false).unwrap().failed);
        let post = parse(&format!(
            "url: {}/missing\nmethod: POST\nbody: x\n",
            server.base
        ))
        .unwrap();
        let skipped = run(&post, true).unwrap();
        assert!(matches!(
            skipped.skipped,
            Some(ember_protocol::Skip::Unknown(reason)) if reason.to_string().contains("send `POST`")
        ));
        let closed = parse("url: http://127.0.0.1:9/\n").unwrap();
        let down = run(&closed, false).unwrap();
        assert!(down.failed);
        assert_eq!(field(&down.data, "status"), Some(&Data::Int(-1)));
    }

    #[test]
    fn https_requests_never_follow_redirects_to_plain_http() {
        let plain = crate::fetch::tests::serve(vec![("/token", 200, b"leaked", None)], false);
        let target = format!("{}/token", plain.base);
        let server = crate::fetch::tests::serve(vec![("/go", 302, target.as_bytes(), None)], true);
        let ca = server.ca.as_ref().unwrap().display().to_string();
        let args = parse(&format!("url: {}/go\nca_path: {ca}\n", server.base)).unwrap();
        let outcome = run(&args, false).unwrap();
        assert!(outcome.failed);
        let Some(Data::Str(message)) = field(&outcome.data, "msg") else {
            panic!("{:?}", outcome.data);
        };
        assert!(
            message.contains("redirected to a plain http address"),
            "{message}"
        );
        assert_eq!(plain.hits("/token"), 0);
        let followed =
            crate::fetch::tests::serve(vec![("/go", 302, target.as_bytes(), None)], false);
        let args = parse(&format!("url: {}/go\n", followed.base)).unwrap();
        assert!(!run(&args, false).unwrap().failed);
        assert_eq!(plain.hits("/token"), 1);
    }
}
