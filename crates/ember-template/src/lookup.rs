use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use ember_model::{Origin, Shape};
use minijinja::value::{Kwargs, Value};
use minijinja::{Environment, Error, ErrorKind};

use crate::Core;
use crate::shape::{Placeholder, Probe};

const MAX_NESTING: usize = 32;
const DEFAULT_CHARS: &str = "ascii_letters, digits and .,:-_";

#[derive(Debug, Default)]
pub(crate) struct Files {
    root: Option<PathBuf>,
    here: Mutex<Vec<(Origin, Weak<Core>)>>,
}

impl Files {
    pub(crate) fn new(root: Option<PathBuf>) -> Self {
        Self {
            root,
            here: Mutex::new(Vec::new()),
        }
    }

    pub(crate) fn enter(&self, origin: &Origin, core: Weak<Core>) {
        if let Ok(mut here) = self.here.lock() {
            here.push((origin.clone(), core));
        }
    }

    pub(crate) fn leave(&self) {
        if let Ok(mut here) = self.here.lock() {
            here.pop();
        }
    }

    fn current(&self) -> Option<(Origin, Weak<Core>, usize)> {
        let here = self.here.lock().ok()?;
        let (origin, core) = here.last()?;
        Some((origin.clone(), core.clone(), here.len()))
    }

    fn checking(&self) -> bool {
        let Some((_, core, _)) = self.current() else {
            return false;
        };
        let Some(core) = core.upgrade() else {
            return false;
        };
        core.bound
            .lock()
            .ok()
            .and_then(|bound| bound.get("check_mode").map(|found| found.value.is_true()))
            .unwrap_or(false)
    }

    fn root(&self, function: &str) -> Result<&Path, Error> {
        self.root.as_deref().ok_or_else(|| {
            invalid(format!(
                "`{function}()` reads files of a playbook, and there is none"
            ))
        })
    }

    fn find(&self, wanted: &str, kind: &str, function: &str) -> Result<PathBuf, Error> {
        let path = Path::new(wanted);
        if path.is_absolute() {
            return if path.is_file() {
                Ok(path.to_path_buf())
            } else {
                Err(invalid(format!("cannot find `{wanted}`")))
            };
        }
        let root = self.root(function)?;
        let mut candidates = Vec::new();
        if let Some((origin, _, _)) = self.current() {
            let written = root.join(&*origin.file);
            if let Some(dir) = written.parent() {
                let role = dir.ancestors().find(|ancestor| {
                    ancestor
                        .parent()
                        .and_then(Path::file_name)
                        .is_some_and(|name| name == "roles")
                });
                if let Some(role) = role {
                    candidates.push(role.join(kind).join(wanted));
                    candidates.push(role.join(wanted));
                }
                candidates.push(dir.join(kind).join(wanted));
                candidates.push(dir.join(wanted));
            }
        }
        candidates.push(root.join(kind).join(wanted));
        candidates.push(root.join(wanted));
        let mut unique: Vec<PathBuf> = Vec::new();
        for candidate in candidates {
            if !unique.contains(&candidate) {
                unique.push(candidate);
            }
        }
        if let Some(found) = unique.iter().find(|candidate| candidate.is_file()) {
            return Ok(found.clone());
        }
        let looked: Vec<String> = unique
            .iter()
            .map(|candidate| format!("`{}`", shown(candidate, root)))
            .collect();
        Err(invalid(format!(
            "cannot find `{wanted}`; looked at {}",
            looked.join(", ")
        )))
    }
}

pub(crate) fn register(
    env: &mut Environment<'static>,
    files: &Arc<Files>,
    probe: &Arc<Probe>,
    tainted: &Arc<AtomicBool>,
) {
    let found = Arc::clone(files);
    env.add_function("file", move |path: String| {
        let text = read(&found.find(&path, "files", "file")?)?;
        Ok(text.trim_end_matches('\n').to_owned())
    });
    let found = Arc::clone(files);
    let secret = Arc::clone(tainted);
    env.add_function("template", move |path: String| {
        let file = found.find(&path, "templates", "template")?;
        let text = read(&file)?;
        let Some((_, core, depth)) = found.current() else {
            return Err(invalid("`template()` is only available while rendering"));
        };
        if depth > MAX_NESTING {
            return Err(invalid(format!(
                "templates are nested deeper than {MAX_NESTING} levels"
            )));
        }
        let Some(core) = core.upgrade() else {
            return Err(invalid("`template()` is only available while rendering"));
        };
        let root = found.root("template")?;
        let origin = Origin {
            file: Arc::from(shown(&file, root)),
            line: 1,
            column: 1,
        };
        let (out, hidden) = core
            .template(&text, &origin)
            .map_err(|error| invalid(error.to_string()))?;
        if hidden {
            secret.store(true, Ordering::Relaxed);
        }
        Ok(out)
    });
    let found = Arc::clone(files);
    let watched = Arc::clone(probe);
    let secret = Arc::clone(tainted);
    env.add_function("pipe", move |command: String| {
        secret.store(true, Ordering::Relaxed);
        if !watched.running.load(Ordering::Relaxed) {
            return Ok(later(
                &watched,
                "the output of a command, read during the run",
            ));
        }
        let root = found.root("pipe")?.to_path_buf();
        piped(&root, &command).map(Value::from)
    });
    let found = Arc::clone(files);
    let watched = Arc::clone(probe);
    let secret = Arc::clone(tainted);
    env.add_function("password", move |path: String, kwargs: Kwargs| {
        let length: usize = kwargs.get::<Option<usize>>("length")?.unwrap_or(20);
        let chars: Option<Vec<String>> = kwargs.get("chars")?;
        kwargs.assert_all_used()?;
        secret.store(true, Ordering::Relaxed);
        let alphabet = alphabet(chars.as_deref())?;
        if length == 0 {
            return Err(invalid("`length` must be at least 1"));
        }
        let wanted = Path::new(&path);
        let file = if wanted.is_absolute() {
            wanted.to_path_buf()
        } else {
            found.root("password")?.join(wanted)
        };
        let _one = passwords().lock();
        if file.is_file() {
            return Ok(Value::from(read(&file)?.trim_end_matches('\n').to_owned()));
        }
        if !watched.running.load(Ordering::Relaxed) || found.checking() {
            return Ok(later(&watched, "a password, made during the run"));
        }
        let password = generate(&alphabet, length)?;
        store(&file, &password)?;
        Ok(Value::from(password))
    });
}

fn later(probe: &Arc<Probe>, what: &str) -> Value {
    probe.touched.store(true, Ordering::Relaxed);
    Placeholder::value(Shape::Unknown, what.to_owned(), probe)
}

fn passwords() -> &'static Mutex<()> {
    static PASSWORDS: OnceLock<Mutex<()>> = OnceLock::new();
    PASSWORDS.get_or_init(|| Mutex::new(()))
}

fn piped(root: &Path, command: &str) -> Result<String, Error> {
    type Outputs = Mutex<HashMap<(PathBuf, String), Result<String, String>>>;
    static OUTPUTS: OnceLock<Outputs> = OnceLock::new();
    let outputs = OUTPUTS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut outputs = outputs
        .lock()
        .map_err(|_| invalid("an earlier command failed while running"))?;
    let key = (root.to_path_buf(), command.to_owned());
    let result = outputs.entry(key).or_insert_with(|| run(root, command));
    result.clone().map_err(invalid)
}

fn run(root: &Path, command: &str) -> Result<String, String> {
    let output = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(command)
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("cannot run `{command}`: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let first = stderr.lines().next().unwrap_or_default();
        let status = output
            .status
            .code()
            .map_or_else(|| "a signal".to_owned(), |code| format!("exit code {code}"));
        return Err(format!("`{command}` failed with {status}: {first}"));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|_| format!("`{command}` printed text that is not UTF-8"))?;
    Ok(text.trim_end_matches('\n').to_owned())
}

fn alphabet(chars: Option<&[String]>) -> Result<Vec<char>, Error> {
    let sets: Vec<&str> = match chars {
        Some(sets) => sets.iter().map(String::as_str).collect(),
        None => vec!["ascii_letters", "digits", ".,:-_"],
    };
    let mut out: Vec<char> = Vec::new();
    for set in sets {
        let add: String = match set {
            "ascii_letters" => ('a'..='z').chain('A'..='Z').collect(),
            "ascii_lowercase" => ('a'..='z').collect(),
            "ascii_uppercase" => ('A'..='Z').collect(),
            "digits" => ('0'..='9').collect(),
            "hexdigits" => ('0'..='9').chain('a'..='f').collect(),
            "punctuation" => "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~".to_owned(),
            literal => literal.to_owned(),
        };
        for c in add.chars() {
            if !out.contains(&c) {
                out.push(c);
            }
        }
    }
    if out.is_empty() {
        return Err(invalid(format!(
            "`chars` has no characters; leave it out for {DEFAULT_CHARS}"
        )));
    }
    Ok(out)
}

fn generate(alphabet: &[char], length: usize) -> Result<String, Error> {
    let size = u32::try_from(alphabet.len()).map_err(|_| invalid("`chars` is too long"))?;
    let limit = u32::MAX - u32::MAX % size;
    let mut random = std::fs::File::open("/dev/urandom")
        .map_err(|error| invalid(format!("cannot read random bytes: {error}")))?;
    let mut out = String::with_capacity(length);
    while out.chars().count() < length {
        let mut bytes = [0u8; 4];
        random
            .read_exact(&mut bytes)
            .map_err(|error| invalid(format!("cannot read random bytes: {error}")))?;
        let number = u32::from_ne_bytes(bytes);
        if number < limit {
            let index = usize::try_from(number % size).unwrap_or_default();
            out.push(alphabet.get(index).copied().unwrap_or('x'));
        }
    }
    Ok(out)
}

fn store(file: &Path, password: &str) -> Result<(), Error> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| invalid(format!("cannot create `{}`: {error}", parent.display())))?;
    }
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file)
        .map_err(|error| invalid(format!("cannot create `{}`: {error}", file.display())))?;
    writeln!(out, "{password}")
        .map_err(|error| invalid(format!("cannot write `{}`: {error}", file.display())))
}

fn read(file: &Path) -> Result<String, Error> {
    let bytes = std::fs::read(file)
        .map_err(|error| invalid(format!("cannot read `{}`: {error}", file.display())))?;
    String::from_utf8(bytes).map_err(|_| invalid(format!("`{}` is not UTF-8 text", file.display())))
}

fn shown(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidOperation, message.into())
}
