#![cfg(test)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::Path;

use common::probe;
use ember_modules::file::Overlay;
use ember_protocol::{Data, Grants, Reply, Skip};
use ember_wasm::{Call, Compiler, Modules, Ran, hash};

struct Host {
    dir: tempfile::TempDir,
    code: String,
    modules: Modules,
    overlay: Overlay,
}

impl Host {
    fn new() -> Self {
        let bytes = Compiler::for_arch(std::env::consts::ARCH)
            .unwrap()
            .precompile(probe())
            .unwrap();
        let code = hash(&bytes);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(&code), &bytes).unwrap();
        Self {
            dir,
            code,
            modules: Modules::new().unwrap(),
            overlay: Overlay::default(),
        }
    }

    fn run(
        &mut self,
        module: &str,
        args: Data,
        check: bool,
        grants: Grants,
    ) -> Result<Reply, String> {
        let call = Call {
            code: &self.code,
            module,
            args,
            check,
            grants,
        };
        match self.modules.run(self.dir.path(), call, &mut self.overlay) {
            Ran::Done(result) => result,
            Ran::Missing => panic!("the code is in place"),
        }
    }
}

fn map(entries: &[(&str, Data)]) -> Data {
    Data::Map(
        entries
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.clone()))
            .collect(),
    )
}

fn text(value: &str) -> Data {
    Data::Str(value.to_owned())
}

fn field(reply: &Reply, name: &str) -> Data {
    let Data::Map(entries) = reply.data.clone().unpack().unwrap() else {
        panic!("data is a map");
    };
    entries
        .into_iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
        .unwrap_or(Data::Null)
}

fn writes(dir: &Path) -> Grants {
    Grants {
        write: vec![format!("{}/**", dir.display())],
        ..Grants::default()
    }
}

#[test]
fn files_are_written_only_inside_the_grants() {
    let mut host = Host::new();
    let target = tempfile::tempdir().unwrap();
    let path = target.path().join("app.conf");
    let args = map(&[
        ("path", text(&path.to_string_lossy())),
        ("content", text("on")),
    ]);
    let reply = host
        .run("files", args.clone(), false, writes(target.path()))
        .unwrap();
    assert!(reply.changed);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "on");
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o640
    );
    assert!(
        !host
            .run("files", args.clone(), false, writes(target.path()))
            .unwrap()
            .changed
    );
    let error = host
        .run("files", args, false, Grants::default())
        .unwrap_err();
    assert!(
        error.contains("is not covered by the module's `read` capability"),
        "{error}"
    );
    let sneaky = format!("{}/../escape", target.path().display());
    let error = host
        .run(
            "files",
            map(&[("path", text(&sneaky)), ("content", text("x"))]),
            false,
            writes(target.path()),
        )
        .unwrap_err();
    assert!(error.contains("without `.` or `..`"), "{error}");
}

#[test]
fn check_mode_writes_into_the_overlay_and_later_reads_are_unknown() {
    let mut host = Host::new();
    let target = tempfile::tempdir().unwrap();
    let path = target.path().join("app.conf");
    let args = map(&[
        ("path", text(&path.to_string_lossy())),
        ("content", text("on")),
    ]);
    let reply = host
        .run("files", args.clone(), true, writes(target.path()))
        .unwrap();
    assert!(reply.changed);
    assert!(!path.exists());
    let again = host
        .run("files", args, true, writes(target.path()))
        .unwrap();
    assert!(matches!(again.skipped, Some(Skip::Unknown(_))), "{again:?}");
}

#[test]
fn commands_run_only_by_prefix_and_not_in_check_mode() {
    let mut host = Host::new();
    let argv = Data::List(vec![text("echo"), text("hi")]);
    let grants = Grants {
        run: vec![vec!["echo".to_owned()]],
        ..Grants::default()
    };
    let reply = host
        .run(
            "exec",
            map(&[("argv", argv.clone())]),
            false,
            grants.clone(),
        )
        .unwrap();
    assert_eq!(field(&reply, "stdout"), text("hi\n"));
    let error = host
        .run("exec", map(&[("argv", argv.clone())]), true, grants)
        .unwrap_err();
    assert!(error.contains("run_while_checking"), "{error}");
    let checking = Grants {
        run_while_checking: vec![vec!["echo".to_owned(), "hi".to_owned()]],
        ..Grants::default()
    };
    assert!(
        host.run("exec", map(&[("argv", argv)]), true, checking.clone())
            .is_ok()
    );
    let other = Data::List(vec![text("echo"), text("bye")]);
    let error = host
        .run("exec", map(&[("argv", other)]), true, checking)
        .unwrap_err();
    assert!(
        error.contains("is not covered by the module's `run` capability"),
        "{error}"
    );
}

#[test]
fn a_program_that_does_not_exist_yet_is_unknown_in_check_mode() {
    let mut host = Host::new();
    let argv = Data::List(vec![text("/nonexistent/bin/python"), text("-V")]);
    let grants = Grants {
        run_while_checking: vec![vec!["/nonexistent/bin/python".to_owned()]],
        run: vec![vec!["/nonexistent/bin/python".to_owned()]],
        ..Grants::default()
    };
    let reply = host
        .run("exec", map(&[("argv", argv.clone())]), true, grants.clone())
        .unwrap();
    assert!(matches!(reply.skipped, Some(Skip::Unknown(_))), "{reply:?}");
    let error = host
        .run("exec", map(&[("argv", argv)]), false, grants)
        .unwrap_err();
    assert!(error.contains("cannot run"), "{error}");
}

#[test]
fn api_calls_reach_granted_sockets_and_only_read_in_check_mode() {
    let mut host = Host::new();
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("api.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0u8; 1024];
        let read = stream.read(&mut request).unwrap();
        assert!(request[..read].starts_with(b"GET /version HTTP/1.1"));
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nv1")
            .unwrap();
    });
    let shown = socket.to_string_lossy().into_owned();
    let grants = Grants {
        api: vec![shown.clone()],
        ..Grants::default()
    };
    let get = map(&[("socket", text(&shown)), ("method", text("GET"))]);
    let reply = host.run("api", get.clone(), true, grants.clone()).unwrap();
    assert_eq!(
        (field(&reply, "status"), field(&reply, "body")),
        (Data::Int(200), text("v1"))
    );
    server.join().unwrap();
    let post = map(&[("socket", text(&shown)), ("method", text("POST"))]);
    let error = host.run("api", post, true, grants).unwrap_err();
    assert!(error.contains("only GET and HEAD"), "{error}");
    let error = host.run("api", get, false, Grants::default()).unwrap_err();
    assert!(error.contains("`api` capability"), "{error}");
}

#[test]
fn a_trap_drops_the_instance_and_the_next_call_starts_fresh() {
    let mut host = Host::new();
    let error = host
        .run("trap", map(&[]), false, Grants::default())
        .unwrap_err();
    assert!(error.starts_with("the module stopped"), "{error}");
    let reply = host
        .run(
            "echo",
            map(&[("x", Data::Int(1))]),
            false,
            Grants::default(),
        )
        .unwrap();
    assert_eq!(field(&reply, "x"), Data::Int(1));
}

#[test]
fn code_is_compiled_for_other_architectures() {
    let compiler = Compiler::for_arch("aarch64").unwrap();
    assert!(!compiler.precompile(probe()).unwrap().is_empty());
    assert_ne!(
        compiler.fingerprint(),
        Compiler::for_arch("x86_64").unwrap().fingerprint()
    );
}

#[test]
fn missing_or_altered_code_is_not_loaded() {
    let mut host = Host::new();
    let call = Call {
        code: "0000",
        module: "echo",
        args: map(&[]),
        check: false,
        grants: Grants::default(),
    };
    assert!(matches!(
        host.modules.run(host.dir.path(), call, &mut host.overlay),
        Ran::Missing
    ));
    let path = host.dir.path().join(&host.code);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.push(0);
    std::fs::write(&path, bytes).unwrap();
    let error = host
        .run("echo", map(&[]), false, Grants::default())
        .unwrap_err();
    assert!(error.contains("it is not loaded"), "{error}");
}

fn echo<S: std::io::Read + std::io::Write + Send + 'static>(mut stream: S) {
    std::thread::spawn(move || {
        let mut buffer = [0u8; 1024];
        while let Ok(read) = stream.read(&mut buffer) {
            if read == 0 || stream.write_all(&buffer[..read]).is_err() {
                break;
            }
        }
    });
}

fn echo_unix(listener: UnixListener) {
    std::thread::spawn(move || listener.incoming().flatten().for_each(echo));
}

fn echo_tcp(listener: std::net::TcpListener) {
    std::thread::spawn(move || listener.incoming().flatten().for_each(echo));
}

fn connects(addresses: &[&str]) -> Grants {
    Grants {
        connect: addresses
            .iter()
            .map(|address| (*address).to_owned())
            .collect(),
        ..Grants::default()
    }
}

#[test]
fn connections_reach_granted_unix_and_tcp_addresses() {
    let mut host = Host::new();
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("echo.sock");
    let unix = UnixListener::bind(&socket).unwrap();
    echo_unix(unix);
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = tcp.local_addr().unwrap().port();
    echo_tcp(tcp);
    let unix_address = socket.to_string_lossy().into_owned();
    let tcp_address = format!("127.0.0.1:{port}");
    for address in [&unix_address, &tcp_address] {
        let args = map(&[("address", text(address)), ("send", text("ping"))]);
        let reply = host
            .run("talk", args.clone(), true, connects(&[address]))
            .unwrap();
        assert_eq!(field(&reply, "reply"), text("ping"));
        let error = host
            .run("talk", args, false, connects(&["127.0.0.1:1"]))
            .unwrap_err();
        assert!(error.contains("`connect` capability"), "{error}");
    }
    let sneaky = format!(
        "{}/../{}/echo.sock",
        dir.path().display(),
        dir.path().file_name().unwrap().to_string_lossy()
    );
    let error = host
        .run(
            "talk",
            map(&[("address", text(&sneaky)), ("send", text("x"))]),
            false,
            connects(&[&sneaky]),
        )
        .unwrap_err();
    assert!(error.contains("without `.` or `..`"), "{error}");
}

#[test]
fn a_kept_connection_works_only_while_the_task_grants_it() {
    let mut host = Host::new();
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("127.0.0.1:{}", tcp.local_addr().unwrap().port());
    echo_tcp(tcp);
    let args = map(&[("address", text(&address)), ("send", text("one"))]);
    host.run("talk", args, false, connects(&[&address]))
        .unwrap();
    let again = map(&[("send", text("two"))]);
    let reply = host
        .run("again", again.clone(), false, connects(&[&address]))
        .unwrap();
    assert_eq!(field(&reply, "reply"), text("two"));
    let error = host
        .run("again", again, false, Grants::default())
        .unwrap_err();
    assert!(error.contains("`connect` capability"), "{error}");
}
