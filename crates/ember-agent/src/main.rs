//! The agent Ember runs on each host: it reads requests on stdin and answers on stdout.

#[cfg(feature = "wasm")]
mod external;

use std::io::{Read, Write};
use std::process::ExitCode;

use ember_protocol::{
    Decoder, Failure, Frame, Hello, Kind, PROTOCOL, Reply, Request, encode, from_body, to_body,
};
use sha2::{Digest, Sha256};

fn main() -> ExitCode {
    match serve(std::io::stdin().lock(), std::io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            let _ = writeln!(std::io::stderr(), "ember-agent: {message}");
            ExitCode::FAILURE
        }
    }
}

fn serve(mut input: impl Read, mut output: impl Write) -> Result<(), String> {
    let hello = Hello {
        protocol: PROTOCOL,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        build: build()?,
    };
    send(
        &mut output,
        Kind::Hello,
        0,
        &to_body(&hello).map_err(|e| e.to_string())?,
    )?;
    let mut decoder = Decoder::new();
    let mut host = Host::default();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = input
            .read(&mut buffer)
            .map_err(|error| format!("cannot read from the controller: {error}"))?;
        if read == 0 {
            return if decoder.buffered() == 0 {
                Ok(())
            } else {
                Err("the controller closed the connection in the middle of a frame".to_owned())
            };
        }
        decoder.push(buffer.get(..read).unwrap_or_default());
        while let Some(frame) = decoder.next_frame().map_err(|error| error.to_string())? {
            handle(&mut output, &mut host, frame)?;
        }
    }
}

#[derive(Debug, Default)]
struct Host {
    session: ember_modules::Session,
    #[cfg(feature = "wasm")]
    external: external::External,
}

fn handle(output: &mut impl Write, host: &mut Host, frame: Frame) -> Result<(), String> {
    match frame.kind {
        Kind::Request => {
            let request: Request = from_body(&frame.body).map_err(|error| error.to_string())?;
            let (kind, body) = match answer(host, request) {
                Ok(reply) => (Kind::Reply, to_body(&reply)),
                Err(message) => (Kind::Failure, to_body(&Failure { message })),
            };
            send(
                output,
                kind,
                frame.request,
                &body.map_err(|e| e.to_string())?,
            )
        }
        Kind::Cancel => Ok(()),
        other => Err(format!("unexpected {other:?} frame from the controller")),
    }
}

fn answer(host: &mut Host, request: Request) -> Result<Reply, String> {
    let timeout = match &request {
        Request::Module { timeout, .. } | Request::External { timeout, .. } => *timeout,
        _ => None,
    };
    ember_modules::process::within(timeout, || work(host, request))
}

fn work(host: &mut Host, request: Request) -> Result<Reply, String> {
    match request {
        Request::Module {
            name, args, check, ..
        } => host.session.run(&name, &args, check).map(Reply::from),
        #[cfg(not(feature = "wasm"))]
        Request::External { module, .. } => Err(format!(
            "this agent was built without external modules, so it cannot run `{module}`"
        )),
        #[cfg(feature = "wasm")]
        Request::External {
            code,
            module,
            args,
            check,
            grants,
            ..
        } => host.external.run(
            &mut host.session,
            external::Call {
                code: &code,
                module: &module,
                args: &args,
                check,
                grants,
            },
        ),
        Request::Forget => {
            host.session.forget();
            Ok(Reply::from(ember_modules::Outcome {
                changed: false,
                failed: false,
                skipped: None,
                changes: Vec::new(),
                data: ember_protocol::Data::Null,
            }))
        }
        Request::Facts => Ok(Reply::from(ember_modules::Outcome {
            changed: false,
            failed: false,
            skipped: None,
            changes: Vec::new(),
            data: ember_modules::facts::gather(),
        })),
        Request::Pending {
            project,
            add,
            clear,
        } => ember_modules::pending::update(&project, &add, &clear).map(|entries| {
            Reply::from(ember_modules::Outcome {
                changed: false,
                failed: false,
                skipped: None,
                changes: Vec::new(),
                data: ember_protocol::Data::List(entries),
            })
        }),
    }
}

fn send(output: &mut impl Write, kind: Kind, request: u32, body: &[u8]) -> Result<(), String> {
    let bytes = encode(&Frame {
        kind,
        request,
        body: body.to_vec(),
    })
    .map_err(|error| error.to_string())?;
    output
        .write_all(&bytes)
        .and_then(|()| output.flush())
        .map_err(|error| format!("cannot write to the controller: {error}"))
}

fn build() -> Result<String, String> {
    let bytes = match std::fs::read("/proc/self/exe") {
        Ok(bytes) => bytes,
        Err(_) => std::env::current_exe()
            .and_then(std::fs::read)
            .map_err(|error| format!("cannot read own executable: {error}"))?,
    };
    Ok(Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}
