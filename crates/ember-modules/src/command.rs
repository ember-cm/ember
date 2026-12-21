use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, Stdio};

use ember_protocol::Data;
use serde::{Deserialize, Serialize};

use crate::{Outcome, map};

pub const NAME: &str = "command";
pub const MAX_OUTPUT: usize = 400 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub argv: Vec<String>,
    pub chdir: Option<String>,
    pub creates: Option<String>,
    pub removes: Option<String>,
    pub stdin: Option<String>,
}

pub fn run(args: Args) -> Result<Outcome, String> {
    if let Some(path) = args
        .creates
        .as_deref()
        .filter(|path| Path::new(path).exists())
    {
        return Ok(skipped(format!("`{path}` exists")));
    }
    if let Some(path) = args
        .removes
        .as_deref()
        .filter(|path| !Path::new(path).exists())
    {
        return Ok(skipped(format!("`{path}` does not exist")));
    }
    let (program, rest) = args
        .argv
        .split_first()
        .ok_or_else(|| "command needs a program to run".to_owned())?;
    let mut command = Command::new(program);
    command
        .args(rest)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if args.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    if let Some(dir) = &args.chdir {
        command.current_dir(dir);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot run `{program}`: {error}"))?;
    let writer = match (args.stdin, child.stdin.take()) {
        (Some(input), Some(mut pipe)) => Some(std::thread::spawn(move || {
            let _ = pipe.write_all(input.as_bytes());
        })),
        _ => None,
    };
    let output = child
        .wait_with_output()
        .map_err(|error| format!("cannot wait for `{program}`: {error}"))?;
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    let rc = match (output.status.code(), output.status.signal()) {
        (Some(code), _) => i64::from(code),
        (None, Some(signal)) => -i64::from(signal),
        (None, None) => -1,
    };
    let (stdout, stdout_truncated) = text(&output.stdout);
    let (stderr, stderr_truncated) = text(&output.stderr);
    let mut entries = vec![
        ("rc", Data::Int(rc)),
        ("stdout", Data::Str(stdout)),
        ("stderr", Data::Str(stderr)),
    ];
    if stdout_truncated {
        entries.push(("stdout_truncated", Data::Bool(true)));
    }
    if stderr_truncated {
        entries.push(("stderr_truncated", Data::Bool(true)));
    }
    Ok(Outcome {
        changed: true,
        failed: rc != 0,
        data: map(entries),
    })
}

fn skipped(reason: String) -> Outcome {
    Outcome {
        changed: false,
        failed: false,
        data: map(vec![
            ("rc", Data::Int(0)),
            ("stdout", Data::Str(String::new())),
            ("stderr", Data::Str(String::new())),
            ("skipped_reason", Data::Str(reason)),
        ]),
    }
}

fn text(bytes: &[u8]) -> (String, bool) {
    let truncated = bytes.len() > MAX_OUTPUT;
    let kept = bytes.get(..MAX_OUTPUT).unwrap_or(bytes);
    let text = String::from_utf8_lossy(kept);
    let text = if truncated {
        text.into_owned()
    } else {
        text.trim_end_matches(['\r', '\n']).to_owned()
    };
    (text, truncated)
}

#[cfg(test)]
mod tests {
    use super::{Args, MAX_OUTPUT, run};
    use ember_protocol::Data;

    fn argv(items: &[&str]) -> Args {
        Args {
            argv: items.iter().map(|item| (*item).to_owned()).collect(),
            ..Args::default()
        }
    }

    fn field<'a>(data: &'a Data, name: &str) -> &'a Data {
        let Data::Map(entries) = data else {
            panic!("not a map")
        };
        &entries.iter().find(|(key, _)| key == name).unwrap().1
    }

    #[test]
    fn runs_a_program_and_reports_its_output() {
        let out = run(argv(&["sh", "-c", "echo out; echo err >&2; exit 3"])).unwrap();
        assert!(out.changed && out.failed);
        assert_eq!(field(&out.data, "rc"), &Data::Int(3));
        assert_eq!(field(&out.data, "stdout"), &Data::Str("out".to_owned()));
        assert_eq!(field(&out.data, "stderr"), &Data::Str("err".to_owned()));
    }

    #[test]
    fn creates_and_removes_skip_the_command() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().into_owned();
        let out = run(Args {
            creates: Some(path.clone()),
            ..argv(&["false"])
        })
        .unwrap();
        assert!(!out.changed && !out.failed);
        let out = run(Args {
            removes: Some(format!("{path}/missing")),
            ..argv(&["false"])
        })
        .unwrap();
        assert!(!out.changed && !out.failed);
    }

    #[test]
    fn chdir_stdin_and_signals() {
        let dir = tempfile::tempdir().unwrap();
        let out = run(Args {
            chdir: Some(dir.path().to_string_lossy().into_owned()),
            stdin: Some("piped".to_owned()),
            ..argv(&["sh", "-c", "cat; pwd"])
        })
        .unwrap();
        let expected = format!("piped{}", dir.path().canonicalize().unwrap().display());
        assert_eq!(field(&out.data, "stdout"), &Data::Str(expected));
        let out = run(argv(&["sh", "-c", "kill -TERM $$"])).unwrap();
        assert_eq!(field(&out.data, "rc"), &Data::Int(-15));
    }

    #[test]
    fn errors_and_large_output() {
        assert!(run(argv(&[])).unwrap_err().contains("needs a program"));
        let message = run(argv(&["/nonexistent/program"])).unwrap_err();
        assert!(
            message.contains("cannot run `/nonexistent/program`"),
            "{message}"
        );
        let out = run(argv(&["head", "-c", "500000", "/dev/zero"])).unwrap();
        assert_eq!(field(&out.data, "stdout_truncated"), &Data::Bool(true));
        let Data::Str(text) = field(&out.data, "stdout") else {
            panic!("no text")
        };
        assert_eq!(text.len(), MAX_OUTPUT);
    }
}
