use ember_module::{Error, Result, read, remove, run, write};

pub const MARKER: &str = "#Ember: ";

pub enum Table {
    User(Option<String>),
    File(String),
}

impl Table {
    pub fn new(user: Option<&str>, cron_file: Option<&str>) -> Self {
        match cron_file {
            Some(name) => Self::File(format!("/etc/cron.d/{name}")),
            None => Self::User(user.map(str::to_owned)),
        }
    }

    pub fn shown(&self) -> String {
        match self {
            Self::File(path) => path.clone(),
            Self::User(Some(user)) => format!("the crontab of {user}"),
            Self::User(None) => "the crontab".to_owned(),
        }
    }

    pub fn is_file(&self) -> bool {
        matches!(self, Self::File(_))
    }

    pub fn load(&self) -> Result<Option<String>> {
        match self {
            Self::File(path) => {
                Ok(read(path)?.map(|content| String::from_utf8_lossy(&content).into_owned()))
            }
            Self::User(user) => {
                let mut argv = vec!["crontab", "-l"];
                if let Some(user) = user {
                    argv.extend(["-u", user]);
                }
                let ran = run(&argv, None)?;
                let stderr = String::from_utf8_lossy(&ran.stderr);
                if ran.code == 0 {
                    Ok(Some(String::from_utf8_lossy(&ran.stdout).into_owned()))
                } else if stderr.contains("no crontab for") {
                    Ok(None)
                } else {
                    Err(Error::failed(format!(
                        "`crontab -l` failed with exit code {}: {}",
                        ran.code,
                        stderr.trim()
                    )))
                }
            }
        }
    }

    pub fn save(&self, lines: &[String]) -> Result<()> {
        let mut content = lines.join("\n");
        if !content.is_empty() {
            content.push('\n');
        }
        match self {
            Self::File(path) if content.is_empty() => remove(path).map(|_| ()),
            Self::File(path) => write(path, content.as_bytes(), Some(0o644)),
            Self::User(user) => {
                let mut argv = vec!["crontab"];
                if let Some(user) = user {
                    argv.extend(["-u", user]);
                }
                argv.push("-");
                let ran = run(&argv, Some(content.as_bytes()))?;
                if ran.code == 0 {
                    Ok(())
                } else {
                    Err(Error::failed(format!(
                        "`crontab` failed with exit code {}: {}",
                        ran.code,
                        String::from_utf8_lossy(&ran.stderr).trim()
                    )))
                }
            }
        }
    }
}

pub fn lines(content: &str) -> Vec<String> {
    content.lines().map(str::to_owned).collect()
}

pub enum Edit {
    Added,
    Updated,
    Removed,
}

pub fn set_job(lines: &mut Vec<String>, name: &str, line: Option<&str>) -> Option<Edit> {
    let marker = format!("{MARKER}{name}");
    let at = lines.iter().position(|found| *found == marker);
    let job = at.map(|at| at + 1).filter(|next| {
        lines
            .get(*next)
            .is_some_and(|found| !found.starts_with(MARKER))
    });
    match (at, line) {
        (None, None) => None,
        (None, Some(line)) => {
            lines.extend([marker, line.to_owned()]);
            Some(Edit::Added)
        }
        (Some(at), None) => {
            lines.drain(at..job.map_or(at + 1, |job| job + 1));
            Some(Edit::Removed)
        }
        (Some(at), Some(line)) => match job {
            Some(job) if lines.get(job).is_some_and(|found| found == line) => None,
            Some(job) => {
                if let Some(slot) = lines.get_mut(job) {
                    *slot = line.to_owned();
                }
                Some(Edit::Updated)
            }
            None => {
                lines.insert(at + 1, line.to_owned());
                Some(Edit::Updated)
            }
        },
    }
}

fn variable(line: &str) -> Option<&str> {
    let (name, _) = line.split_once('=')?;
    let name = name.trim();
    let valid = !name.is_empty()
        && !name.starts_with('#')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    valid.then_some(name)
}

pub fn set_env(lines: &mut Vec<String>, name: &str, line: Option<&str>) -> Option<Edit> {
    let at = lines.iter().position(|found| variable(found) == Some(name));
    match (at, line) {
        (None, None) => None,
        (Some(at), None) => {
            lines.remove(at);
            Some(Edit::Removed)
        }
        (Some(at), Some(line)) => {
            let slot = lines.get_mut(at)?;
            if slot == line {
                return None;
            }
            *slot = line.to_owned();
            Some(Edit::Updated)
        }
        (None, Some(line)) => {
            let after = lines
                .iter()
                .take_while(|found| {
                    variable(found).is_some()
                        || found.starts_with('#') && !found.starts_with(MARKER)
                })
                .count();
            lines.insert(after, line.to_owned());
            Some(Edit::Added)
        }
    }
}
