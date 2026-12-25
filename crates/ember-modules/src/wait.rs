use std::io::Read;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use ember_model::{Error, Node, Value};
use ember_protocol::{Data, Text};
use regex_lite::Regex;
use serde::{Deserialize, Serialize};

use crate::args::{fields, text};
use crate::textfile::{compile, pattern};
use crate::{Outcome, map};

pub const NAME: &str = "wait_for";
const READ_LIMIT: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Watch {
    Time,
    Port { host: String, port: u16 },
    Path(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub watch: Watch,
    pub gone: bool,
    pub search: Option<String>,
    pub timeout: u64,
    pub delay: u64,
    pub sleep: u64,
    pub connect_timeout: u64,
    pub msg: Option<String>,
}

pub fn from_node(node: &Node) -> Result<Args, Error> {
    let entries = fields(
        NAME,
        node,
        &[
            "host",
            "port",
            "path",
            "state",
            "search_regex",
            "timeout",
            "delay",
            "sleep",
            "connect_timeout",
            "msg",
        ],
    )?;
    let seconds = |key: &str, default: u64| match entries.get(key) {
        None => Ok(default),
        Some(found) => match found.value {
            Value::Int(number) => u64::try_from(number).ok(),
            _ => None,
        }
        .filter(|number| *number <= 7 * 24 * 60 * 60)
        .ok_or_else(|| {
            Error::new(
                found.origin.clone(),
                format!("`{key}` must be a number of seconds"),
            )
        }),
    };
    let watch = match (entries.get("port"), entries.get("path")) {
        (Some(_), Some(path)) => {
            return Err(Error::new(
                path.origin.clone(),
                "give `port` or `path`, not both",
            ));
        }
        (Some(port), None) => {
            let number = match port.value {
                Value::Int(number) => u16::try_from(number).ok().filter(|number| *number > 0),
                _ => None,
            }
            .ok_or_else(|| Error::new(port.origin.clone(), "`port` must be a port number"))?;
            let host = match entries.get("host") {
                Some(host) => text(host, "host")?,
                None => "127.0.0.1".to_owned(),
            };
            Watch::Port { host, port: number }
        }
        (None, Some(path)) => {
            let found = text(path, "path")?;
            if !found.starts_with('/') {
                return Err(Error::new(
                    path.origin.clone(),
                    format!("`path` must be absolute, not `{found}`"),
                ));
            }
            Watch::Path(found)
        }
        (None, None) => {
            if let Some(host) = entries.get("host") {
                return Err(Error::new(host.origin.clone(), "`host` needs `port`"));
            }
            Watch::Time
        }
    };
    let gone = match entries.get("state") {
        None => false,
        Some(state) => match text(state, "state")?.as_str() {
            "started" | "present" => false,
            "stopped" | "absent" => true,
            "drained" => {
                return Err(Error::new(
                    state.origin.clone(),
                    "`state: drained` is not supported yet",
                ));
            }
            other => {
                return Err(Error::new(
                    state.origin.clone(),
                    format!("`state` cannot be `{other}`"),
                )
                .hint("it is one of started, stopped, present, absent"));
            }
        },
    };
    let search = entries
        .get("search_regex")
        .map(|found| pattern(found, "search_regex"))
        .transpose()?;
    if search.is_some() && (gone || watch == Watch::Time) {
        return Err(Error::new(
            node.origin.clone(),
            "`search_regex` needs `port` or `path` and waits for them to start",
        ));
    }
    Ok(Args {
        watch,
        gone,
        search,
        timeout: seconds("timeout", 300)?,
        delay: seconds("delay", 0)?,
        sleep: seconds("sleep", 1)?.max(1),
        connect_timeout: seconds("connect_timeout", 5)?.max(1),
        msg: entries
            .get("msg")
            .map(|found| text(found, "msg"))
            .transpose()?,
    })
}

fn groups(regex: &Regex, haystack: &str) -> Option<Vec<String>> {
    regex.captures(haystack).map(|captures| {
        captures
            .iter()
            .skip(1)
            .map(|group| group.map_or(String::new(), |found| found.as_str().to_owned()))
            .collect()
    })
}

fn connect(host: &str, port: u16, timeout: Duration) -> Option<TcpStream> {
    let addresses = (host, port).to_socket_addrs().ok()?;
    addresses
        .into_iter()
        .find_map(|address| TcpStream::connect_timeout(&address, timeout).ok())
}

fn banner(mut stream: TcpStream, regex: &Regex, until: Instant) -> Option<Vec<String>> {
    let mut seen = Vec::new();
    let mut chunk = [0u8; 4096];
    while seen.len() < READ_LIMIT {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || stream.set_read_timeout(Some(left)).is_err() {
            return None;
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(read) => seen.extend_from_slice(chunk.get(..read).unwrap_or_default()),
        }
        if let Some(found) = groups(regex, &String::from_utf8_lossy(&seen)) {
            return Some(found);
        }
    }
    None
}

fn probe(args: &Args, regex: Option<&Regex>) -> Option<Vec<String>> {
    let timeout = Duration::from_secs(args.connect_timeout);
    match (&args.watch, regex) {
        (Watch::Time, _) => None,
        (Watch::Port { host, port }, None) => {
            let open = connect(host, *port, timeout).is_some();
            (open != args.gone).then(Vec::new)
        }
        (Watch::Port { host, port }, Some(regex)) => connect(host, *port, timeout)
            .and_then(|stream| banner(stream, regex, Instant::now() + timeout)),
        (Watch::Path(path), None) => (Path::new(path).exists() != args.gone).then(Vec::new),
        (Watch::Path(path), Some(regex)) => std::fs::read(path)
            .ok()
            .and_then(|content| groups(regex, &String::from_utf8_lossy(&content))),
    }
}

fn waited_for(args: &Args) -> Text {
    let state = |up: &str, down: &str| {
        if args.gone {
            down.to_owned()
        } else {
            up.to_owned()
        }
    };
    match &args.watch {
        Watch::Time => Text::new().plain(format!("{} seconds", args.timeout)),
        Watch::Port { host, port } => Text::new()
            .plain("port ")
            .name(port)
            .plain(" on ")
            .name(host)
            .plain(state(" to open", " to close")),
        Watch::Path(path) => Text::new()
            .path(path)
            .plain(state(" to appear", " to go away")),
    }
}

pub fn run(args: &Args, check: bool) -> Result<Outcome, String> {
    let regex = args
        .search
        .as_deref()
        .map(|found| compile(&format!("(?m){found}")))
        .transpose()?;
    if check {
        return Ok(match probe(args, regex.as_ref()) {
            Some(found) => outcome(args, 0, found),
            None => Outcome::unknown(Text::new().plain("would wait for ").then(waited_for(args))),
        });
    }
    sleep(Duration::from_secs(args.delay));
    let started = Instant::now();
    let deadline = started + Duration::from_secs(args.timeout);
    if args.watch == Watch::Time {
        sleep(Duration::from_secs(args.timeout));
        return Ok(outcome(args, started.elapsed().as_secs(), Vec::new()));
    }
    loop {
        if let Some(found) = probe(args, regex.as_ref()) {
            return Ok(outcome(args, started.elapsed().as_secs(), found));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(args.msg.clone().unwrap_or_else(|| {
                format!(
                    "gave up after {} seconds waiting for {}",
                    args.timeout,
                    waited_for(args)
                )
            }));
        }
        sleep(left.min(Duration::from_secs(args.sleep)));
    }
}

fn outcome(args: &Args, elapsed: u64, found: Vec<String>) -> Outcome {
    let mut data = vec![
        (
            "elapsed",
            Data::Int(i64::try_from(elapsed).unwrap_or(i64::MAX)),
        ),
        (
            "state",
            Data::Str(if args.gone { "stopped" } else { "started" }.to_owned()),
        ),
        (
            "match_groups",
            Data::List(found.into_iter().map(Data::Str).collect()),
        ),
    ];
    match &args.watch {
        Watch::Port { port, .. } => data.push(("port", Data::Int(i64::from(*port)))),
        Watch::Path(path) => data.push(("path", Data::Str(path.clone()))),
        Watch::Time => {}
    }
    Outcome {
        changed: false,
        failed: false,
        skipped: None,
        changes: Vec::new(),
        data: map(data),
    }
}

#[cfg(test)]
mod tests {
    use super::{Args, from_node, run};
    use ember_protocol::Data;
    use std::io::Write;
    use std::net::TcpListener;
    use std::time::Instant;

    fn field(data: &Data, key: &str) -> Option<Data> {
        match data {
            Data::Map(entries) => entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone()),
            _ => None,
        }
    }

    fn parse(yaml: &str) -> Result<Args, String> {
        from_node(&ember_yaml::load(yaml, "t.yml").unwrap()).map_err(|error| error.to_string())
    }

    #[test]
    fn ports_are_waited_for_until_they_open_and_answer() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let open = parse(&format!("port: {port}\ntimeout: 5\n")).unwrap();
        assert_eq!(
            field(&run(&open, false).unwrap().data, "elapsed"),
            Some(Data::Int(0))
        );
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten().take(2) {
                let mut stream = stream;
                let _ = stream.write_all(b"SSH-2.0-OpenSSH_9.9\r\n");
            }
        });
        let banner = parse(&format!(
            "port: {port}\nsearch_regex: 'OpenSSH_([0-9.]+)'\ntimeout: 5\n"
        ))
        .unwrap();
        let found = run(&banner, false).unwrap();
        assert_eq!(
            field(&found.data, "match_groups"),
            Some(Data::List(vec![Data::Str("9.9".to_owned())]))
        );
        let closed = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let never = parse(&format!("port: {closed}\ntimeout: 1\nmsg: still closed\n")).unwrap();
        let started = Instant::now();
        assert_eq!(run(&never, false).unwrap_err(), "still closed");
        assert!(started.elapsed().as_secs_f64() < 3.0);
        assert!(run(&never, true).unwrap().skipped.is_some());
        let stopped = parse(&format!("port: {closed}\nstate: stopped\n")).unwrap();
        assert!(run(&stopped, false).is_ok());
    }

    #[test]
    fn paths_are_waited_for_until_they_appear_or_go() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ready");
        let shown = path.display();
        let gone = parse(&format!("path: {shown}\nstate: absent\n")).unwrap();
        assert!(run(&gone, false).is_ok());
        let missing = parse(&format!("path: {shown}\ntimeout: 1\n")).unwrap();
        assert!(
            run(&missing, false)
                .unwrap_err()
                .contains("gave up after 1 seconds waiting for")
        );
        let writer = path.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            std::fs::write(writer, "booting\nstatus: ready\n").unwrap();
        });
        let ready = parse(&format!(
            "path: {shown}\nsearch_regex: '^status: (\\w+)$'\ntimeout: 5\n"
        ))
        .unwrap();
        let found = run(&ready, false).unwrap();
        assert_eq!(
            field(&found.data, "match_groups"),
            Some(Data::List(vec![Data::Str("ready".to_owned())]))
        );
    }

    #[test]
    fn reads_arguments() {
        for (yaml, message) in [
            ("port: 80\npath: /x\n", "not both"),
            ("port: 70000\n", "must be a port number"),
            ("path: x\n", "must be absolute"),
            ("host: db\n", "`host` needs `port`"),
            ("port: 80\nstate: drained\n", "not supported yet"),
            (
                "port: 80\nstate: stopped\nsearch_regex: x\n",
                "`search_regex` needs",
            ),
            ("port: 80\ntimeout: -1\n", "must be a number of seconds"),
            (
                "port: 80\nexclude_hosts: [a]\n",
                "has no argument `exclude_hosts`",
            ),
        ] {
            let error = parse(yaml).unwrap_err();
            assert!(error.contains(message), "{yaml}: {error}");
        }
    }
}
