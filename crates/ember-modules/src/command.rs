use ember_protocol::Text;
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, Stdio};

use ember_model::{Error, Map, Node, Value};
use ember_protocol::Data;
use serde::{Deserialize, Serialize};

use crate::args::{fields, secret, text, texts};
use crate::{Outcome, map};

pub const NAME: &str = "command";
pub const SHELL: &str = "shell";
pub const RUNNERS: &[&str] = &[NAME, SHELL];
pub const MAX_OUTPUT: usize = 400 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub argv: Vec<String>,
    pub chdir: Option<String>,
    pub creates: Option<String>,
    pub removes: Option<String>,
    pub stdin: Option<String>,
    pub environment: Vec<(String, String)>,
}

pub fn with_environment(
    module: &str,
    node: &Node,
    environment: Vec<(String, String)>,
) -> Result<Vec<u8>, Error> {
    let mut args = if module == SHELL {
        shell_from_node(node)?
    } else {
        from_node(node)?
    };
    args.environment = environment;
    ember_protocol::to_body(&args)
        .map_err(|error| Error::new(node.origin.clone(), error.to_string()))
}

pub const ARGUMENTS: &[&str] = &["cmd", "argv", "chdir", "creates", "removes", "stdin"];
pub const SHELL_ARGUMENTS: &[&str] = &["cmd", "chdir", "creates", "removes", "stdin", "executable"];

pub fn from_node(node: &Node) -> Result<Args, Error> {
    if let Value::Str(_) = &node.value {
        return Ok(Args {
            argv: split(node)?,
            ..Args::default()
        });
    }
    let entries = fields(NAME, node, ARGUMENTS)?;
    let mut args = Args::default();
    match (entries.get("cmd"), entries.get("argv")) {
        (Some(cmd), None) => args.argv = split(cmd)?,
        (None, Some(argv)) => {
            refuse_secret(argv, "argv")?;
            args.argv = texts(argv, "argv")?;
            if args.argv.is_empty() {
                return Err(Error::new(argv.origin.clone(), "`argv` is empty"));
            }
        }
        (Some(_), Some(argv)) => {
            return Err(Error::new(
                argv.origin.clone(),
                "`command` takes either `cmd` or `argv`, not both",
            ));
        }
        (None, None) => {
            return Err(Error::new(
                node.origin.clone(),
                "`command` needs `cmd` or `argv`",
            ));
        }
    }
    options(entries, &mut args)?;
    Ok(args)
}

pub fn shell_from_node(node: &Node) -> Result<Args, Error> {
    let mut args = Args::default();
    let (script, executable) = if let Value::Str(_) = &node.value {
        (node, None)
    } else {
        let entries = fields(SHELL, node, SHELL_ARGUMENTS)?;
        let Some(script) = entries.get("cmd") else {
            return Err(Error::new(node.origin.clone(), "`shell` needs `cmd`"));
        };
        options(entries, &mut args)?;
        let executable = entries
            .get("executable")
            .map(|value| {
                let path = text(value, "executable")?;
                if path.starts_with('/') {
                    Ok(path)
                } else {
                    Err(Error::new(
                        value.origin.clone(),
                        "`executable` must be an absolute path, such as /bin/bash",
                    ))
                }
            })
            .transpose()?;
        (script, executable)
    };
    refuse_script_secret(script)?;
    let text = text(script, "cmd")?;
    if text.trim().is_empty() {
        return Err(Error::new(script.origin.clone(), "the script is empty"));
    }
    args.argv = vec![
        executable.unwrap_or_else(|| "/bin/sh".to_owned()),
        "-c".to_owned(),
        text,
    ];
    Ok(args)
}

fn options(entries: &Map, args: &mut Args) -> Result<(), Error> {
    let optional = |key: &str| entries.get(key).map(|value| text(value, key)).transpose();
    args.chdir = optional("chdir")?;
    args.creates = optional("creates")?;
    args.removes = optional("removes")?;
    args.stdin = optional("stdin")?;
    Ok(())
}

pub fn exposed(module: &str, node: &Node) -> Result<(), Error> {
    let (line, path) = match &node.value {
        Value::Map(entries) => match (entries.get("cmd"), entries.get("argv")) {
            (Some(cmd), _) => (cmd, "cmd"),
            (None, Some(argv)) => (argv, "argv"),
            (None, None) => return Ok(()),
        },
        _ => (node, "cmd"),
    };
    if module == SHELL {
        refuse_script_secret(line)
    } else {
        refuse_secret(line, path)
    }
}

fn refuse_script_secret(script: &Node) -> Result<(), Error> {
    if secret(script) {
        return Err(Error::new(
            script.origin.clone(),
            "the script contains a secret, and it is passed on a command line visible to other users",
        )
        .hint("pass the secret in `environment` and use it as `$NAME` in the script"));
    }
    Ok(())
}

fn refuse_secret(node: &Node, path: &str) -> Result<(), Error> {
    if secret(node) {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{path}` contains a secret, and command lines are visible to other users"),
        )
        .hint("pass the secret on `stdin` instead"));
    }
    Ok(())
}

fn split(node: &Node) -> Result<Vec<String>, Error> {
    refuse_secret(node, "cmd")?;
    let line = text(node, "cmd")?;
    let words = shlex::split(&line)
        .ok_or_else(|| Error::new(node.origin.clone(), "the command has an unclosed quote"))?;
    if words.is_empty() {
        return Err(Error::new(node.origin.clone(), "the command is empty"));
    }
    if let Some(operator) = unquoted_operator(&line) {
        return Err(Error::new(
            node.origin.clone(),
            format!("`{operator}` is shell syntax, but `command` runs the program without a shell"),
        )
        .hint("use `shell` to run it through a shell, or quote it if the program should get it as an argument"));
    }
    Ok(words)
}

fn unquoted_operator(line: &str) -> Option<char> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in line.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match (quote, c) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('"'), '\\') | (None, '\\') => escaped = true,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '|' | ';' | '&' | '<' | '>' | '`') => return Some(c),
            (None, _) => {}
        }
    }
    None
}

pub fn run(args: Args) -> Result<Outcome, String> {
    if let Some(path) = args
        .creates
        .as_deref()
        .filter(|path| Path::new(path).exists())
    {
        return Ok(Outcome::skipped(Text::new().path(path).plain(" exists")));
    }
    if let Some(path) = args
        .removes
        .as_deref()
        .filter(|path| !Path::new(path).exists())
    {
        return Ok(Outcome::skipped(
            Text::new().path(path).plain(" does not exist"),
        ));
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
    command.envs(args.environment.iter().map(|(key, value)| (key, value)));
    let mut child = match crate::process::spawn(&mut command) {
        Ok(child) => child,
        Err(error) => {
            let rc = if error.kind() == std::io::ErrorKind::NotFound {
                127
            } else {
                126
            };
            let message = format!("cannot run `{program}`: {error}");
            return Ok(Outcome {
                changed: false,
                failed: true,
                skipped: None,
                changes: Vec::new(),
                data: map(vec![
                    ("rc", Data::Int(rc)),
                    ("stdout", Data::Str(String::new())),
                    ("stderr", Data::Str(message.clone())),
                    ("msg", Data::Str(message)),
                ]),
            });
        }
    };
    let writer = match (args.stdin, child.stdin.take()) {
        (Some(input), Some(mut pipe)) => Some(std::thread::spawn(move || {
            let _ = pipe.write_all(input.as_bytes());
        })),
        _ => None,
    };
    let output = crate::process::wait(child)
        .map_err(|error| format!("cannot wait for `{program}`: {error}"))?;
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    let rc = match (output.status.code(), output.status.signal()) {
        (Some(code), _) => i64::from(code),
        (None, Some(signal)) => -i64::from(signal),
        (None, None) => -1,
    };
    let (stdout, stdout_truncated) = output_text(&output.stdout);
    let (stderr, stderr_truncated) = output_text(&output.stderr);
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
        skipped: None,
        changes: Vec::new(),
        data: map(entries),
    })
}

fn output_text(bytes: &[u8]) -> (String, bool) {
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
    use super::{Args, MAX_OUTPUT, from_node, run, shell_from_node};
    use ember_model::{Node, Tag, Value};
    use ember_protocol::Data;

    fn node(source: &str) -> Node {
        ember_yaml::load(source, "tasks.yml").unwrap()
    }

    fn parse_error(source: &str) -> String {
        from_node(&node(source)).unwrap_err().to_string()
    }

    #[test]
    fn reads_free_form_and_argument_maps() {
        let args = from_node(&node("echo 'two words' x")).unwrap();
        assert_eq!(args.argv, ["echo", "two words", "x"]);
        let args = from_node(&node("{cmd: ls -l, chdir: /tmp, creates: /x, stdin: hi}")).unwrap();
        assert_eq!(args.argv, ["ls", "-l"]);
        assert_eq!(args.chdir.as_deref(), Some("/tmp"));
        assert_eq!(args.creates.as_deref(), Some("/x"));
        assert_eq!(args.stdin.as_deref(), Some("hi"));
        let args = from_node(&node("{argv: [a, 'b c', 8080]}")).unwrap();
        assert_eq!(args.argv, ["a", "b c", "8080"]);
        assert!(from_node(&node("{argv: [a, true]}")).is_err());
    }

    #[test]
    fn wrong_arguments_are_explained() {
        let message = parse_error("{cmd: ls, chdri: /tmp}");
        assert!(
            message.contains("tasks.yml:1:18: `command` has no argument `chdri`"),
            "{message}"
        );
        assert!(message.contains("did you mean `chdir`?"), "{message}");
        assert!(parse_error("{cmd: ls, argv: [ls]}").contains("not both"));
        assert!(parse_error("{chdir: /tmp}").contains("needs `cmd` or `argv`"));
        assert!(parse_error("\"echo 'open\"").contains("unclosed quote"));
        assert!(parse_error("''").contains("is empty"));
        assert!(parse_error("{cmd: ls, creates: 1}").contains("must be text"));
        let message = parse_error("cat /etc/hosts | grep x");
        assert!(message.contains("`|` is shell syntax"), "{message}");
        assert!(from_node(&node("echo '|' \\; \"a>b\"")).is_ok());
        assert!(parse_error("run 2>&1").contains("`>` is shell syntax"));
    }

    #[test]
    fn a_shell_script_runs_through_the_shell() {
        let args = shell_from_node(&node("ls | wc -l")).unwrap();
        assert_eq!(args.argv, ["/bin/sh", "-c", "ls | wc -l"]);
        let args = shell_from_node(&node(
            "{cmd: 'echo $0 && pwd', executable: /bin/bash, chdir: /tmp, creates: /x}",
        ))
        .unwrap();
        assert_eq!(args.argv, ["/bin/bash", "-c", "echo $0 && pwd"]);
        assert_eq!(args.chdir.as_deref(), Some("/tmp"));
        assert_eq!(args.creates.as_deref(), Some("/x"));
        let out = run(shell_from_node(&node("printf 'a\\nb\\n' | wc -l")).unwrap()).unwrap();
        assert_eq!(field(&out.data, "stdout"), &Data::Str("2".to_owned()));
        let error = |source: &str| shell_from_node(&node(source)).unwrap_err().to_string();
        assert!(error("{executable: bash, cmd: ls}").contains("absolute path"));
        assert!(error("{chdir: /tmp}").contains("`shell` needs `cmd`"));
        assert!(error("{cmd: '  '}").contains("the script is empty"));
        assert!(error("{cmd: ls, argv: [ls]}").contains("argv"));
        let mut task = node("{cmd: 'curl -u $TOKEN x'}");
        if let Value::Map(entries) = &mut task.value {
            entries.get_mut("cmd").unwrap().tag = Some(Tag::Secret);
        }
        let message = shell_from_node(&task).unwrap_err().to_string();
        assert!(message.contains("visible to other users"), "{message}");
        assert!(message.contains("`environment`"), "{message}");
    }

    #[test]
    fn secrets_stay_out_of_command_lines() {
        let mut task = node("{cmd: mysql -p, stdin: pw}");
        if let Value::Map(entries) = &mut task.value {
            entries.get_mut("stdin").unwrap().tag = Some(Tag::Secret);
        }
        assert!(from_node(&task).is_ok());
        let mut task = node("{argv: [mysql, pw]}");
        if let Value::Map(entries) = &mut task.value
            && let Some(Value::List(items)) = entries.get_mut("argv").map(|n| &mut n.value)
        {
            items[1].tag = Some(Tag::Secret);
        }
        let message = from_node(&task).unwrap_err().to_string();
        assert!(message.contains("visible to other users"), "{message}");
        assert!(message.contains("on `stdin`"), "{message}");
    }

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
        let missing = run(argv(&["/nonexistent/program"])).unwrap();
        assert!(missing.failed && !missing.changed);
        assert_eq!(field(&missing.data, "rc"), &Data::Int(127));
        assert!(matches!(
            field(&missing.data, "msg"),
            Data::Str(message) if message.contains("cannot run `/nonexistent/program`")
        ));
        let out = run(argv(&["head", "-c", "500000", "/dev/zero"])).unwrap();
        assert_eq!(field(&out.data, "stdout_truncated"), &Data::Bool(true));
        let Data::Str(text) = field(&out.data, "stdout") else {
            panic!("no text")
        };
        assert_eq!(text.len(), MAX_OUTPUT);
    }
}
