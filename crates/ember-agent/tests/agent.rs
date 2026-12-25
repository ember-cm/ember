#![cfg(test)]

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};

use ember_modules::command;
use ember_protocol::{
    Data, Decoder, Failure, Frame, Hello, Kind, PROTOCOL, Reply, Request, encode, from_body,
    to_body,
};

struct Agent {
    child: Child,
    decoder: Decoder,
}

impl Agent {
    fn start() -> Self {
        let child = Command::new(env!("CARGO_BIN_EXE_ember-agent"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            child,
            decoder: Decoder::new(),
        }
    }

    fn send(&mut self, kind: Kind, request: u32, body: Vec<u8>) {
        let bytes = encode(&Frame {
            kind,
            request,
            body,
        })
        .unwrap();
        self.child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(&bytes)
            .unwrap();
    }

    fn receive(&mut self) -> Frame {
        let mut buffer = [0u8; 4096];
        loop {
            if let Some(frame) = self.decoder.next_frame().unwrap() {
                return frame;
            }
            let read = self
                .child
                .stdout
                .as_mut()
                .unwrap()
                .read(&mut buffer)
                .unwrap();
            assert!(read > 0, "the agent closed its output");
            self.decoder.push(&buffer[..read]);
        }
    }

    fn call(&mut self, request: u32, argv: &[&str]) -> Frame {
        let args = command::Args {
            argv: argv.iter().map(|item| (*item).to_owned()).collect(),
            ..command::Args::default()
        };
        let body = to_body(&Request::Module {
            name: "command".to_owned(),
            args: to_body(&args).unwrap(),
            check: false,
            timeout: None,
        })
        .unwrap();
        self.send(Kind::Request, request, body);
        self.receive()
    }

    fn finish(mut self) -> (bool, String) {
        drop(self.child.stdin.take());
        let output = self.child.wait_with_output().unwrap();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }
}

fn own_hash() -> String {
    use sha2::{Digest, Sha256};
    let bytes = std::fs::read(env!("CARGO_BIN_EXE_ember-agent")).unwrap();
    Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn greets_with_its_build_hash_and_runs_commands() {
    let mut agent = Agent::start();
    let hello = agent.receive();
    assert_eq!(hello.kind, Kind::Hello);
    let hello: Hello = from_body(&hello.body).unwrap();
    assert_eq!(hello.protocol, PROTOCOL);
    assert_eq!(hello.build, own_hash());

    let reply = agent.call(7, &["sh", "-c", "echo hi; exit 2"]);
    assert_eq!((reply.kind, reply.request), (Kind::Reply, 7));
    let reply: Reply = from_body(&reply.body).unwrap();
    assert!(reply.changed && reply.failed);
    let Data::Map(entries) = reply.data.unpack().unwrap() else {
        panic!("not a map")
    };
    assert!(entries.contains(&("stdout".to_owned(), Data::Str("hi".to_owned()))));

    let missing = agent.call(8, &["/nonexistent/program"]);
    assert_eq!((missing.kind, missing.request), (Kind::Reply, 8));
    let missing: Reply = from_body(&missing.body).unwrap();
    assert!(missing.failed && !missing.changed);
    let Data::Map(entries) = missing.data.unpack().unwrap() else {
        panic!("not a map")
    };
    assert!(entries.contains(&("rc".to_owned(), Data::Int(127))));
    assert!(entries.iter().any(|(key, value)| key == "msg"
        && matches!(value, Data::Str(text) if text.contains("cannot run"))));

    let (ok, stderr) = agent.finish();
    assert!(ok, "{stderr}");
}

#[test]
fn unknown_modules_fail_without_ending_the_agent() {
    let mut agent = Agent::start();
    agent.receive();
    let body = to_body(&Request::Module {
        name: "nope".to_owned(),
        args: Vec::new(),
        check: false,
        timeout: None,
    })
    .unwrap();
    agent.send(Kind::Request, 1, body);
    let failure: Failure = from_body(&agent.receive().body).unwrap();
    assert!(failure.message.contains("unknown module `nope`"));
    let reply = agent.call(2, &["true"]);
    assert_eq!(reply.kind, Kind::Reply);
    assert!(agent.finish().0);
}

#[test]
fn a_bad_frame_ends_the_agent_with_a_reason() {
    let mut agent = Agent::start();
    agent.receive();
    agent
        .child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(&[0, 0, 0, 5, 99, 0, 0, 0, 1])
        .unwrap();
    let (ok, stderr) = agent.finish();
    assert!(!ok);
    assert!(stderr.contains("unknown frame type 99"), "{stderr}");
}

#[test]
fn a_frame_cut_off_by_the_controller_is_an_error() {
    let mut agent = Agent::start();
    agent.receive();
    agent
        .child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(&[0, 0, 0, 9, 2])
        .unwrap();
    let (ok, stderr) = agent.finish();
    assert!(!ok);
    assert!(stderr.contains("middle of a frame"), "{stderr}");
}
