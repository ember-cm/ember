use std::cell::RefCell;
use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

struct Limit {
    deadline: Instant,
    expired: Arc<AtomicBool>,
}

thread_local! {
    static LIMIT: RefCell<Option<Limit>> = const { RefCell::new(None) };
}

fn current() -> Option<(Instant, Arc<AtomicBool>)> {
    LIMIT.with_borrow(|limit| {
        limit
            .as_ref()
            .map(|limit| (limit.deadline, Arc::clone(&limit.expired)))
    })
}

pub fn within<T>(
    seconds: Option<u32>,
    work: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let Some(seconds) = seconds else {
        return work();
    };
    let expired = Arc::new(AtomicBool::new(false));
    LIMIT.set(Some(Limit {
        deadline: Instant::now() + Duration::from_secs(seconds.into()),
        expired: Arc::clone(&expired),
    }));
    let result = work();
    LIMIT.set(None);
    if expired.load(Ordering::Relaxed) {
        return Err(format!("the task timed out after {seconds} s"));
    }
    result
}

pub(crate) fn spawn(command: &mut Command) -> io::Result<Child> {
    if let Some((deadline, expired)) = current() {
        if Instant::now() >= deadline {
            expired.store(true, Ordering::Relaxed);
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the time is up"));
        }
        command.process_group(0);
    }
    command.spawn()
}

pub(crate) fn wait(child: Child) -> io::Result<Output> {
    let Some((deadline, expired)) = current() else {
        return child.wait_with_output();
    };
    let group = i32::try_from(child.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw);
    let (done, stop) = std::sync::mpsc::channel::<()>();
    let watchdog = std::thread::spawn(move || {
        let left = deadline.saturating_duration_since(Instant::now());
        if stop.recv_timeout(left) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            expired.store(true, Ordering::Relaxed);
            if let Some(group) = group {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
        }
    });
    let output = child.wait_with_output();
    drop(done);
    let _ = watchdog.join();
    output
}

pub(crate) fn output(command: &mut Command) -> io::Result<Output> {
    wait(spawn(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )?)
}

pub(crate) fn program(name: &str, args: &[&str]) -> Result<String, String> {
    let output = output(Command::new(name).args(args).env("LC_ALL", "C"))
        .map_err(|error| format!("cannot run `{name}`: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "`{name}` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

pub(crate) struct Ran {
    pub(crate) code: i32,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

pub(crate) fn execute(argv: &[String], stdin: Option<&[u8]>) -> Result<Ran, String> {
    let (program, args) = argv.split_first().ok_or("an empty command line")?;
    let mut child = spawn(
        Command::new(program)
            .args(args)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .map_err(|error| format!("cannot run `{program}`: {error}"))?;
    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let input = input.to_vec();
        std::thread::spawn(move || pipe.write_all(&input));
    }
    let output = wait(child).map_err(|error| format!("cannot wait for `{program}`: {error}"))?;
    Ok(Ran {
        code: output.status.code().unwrap_or(-1),
        stdout: output.stdout,
        stderr: output.stderr,
    })
}
