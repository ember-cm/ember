use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ember_protocol::{Data, Notice};

use crate::copy::digest;

pub fn update(project: &str, add: &[Notice], clear: &[Notice]) -> Result<Vec<Data>, String> {
    if project.is_empty()
        || !project
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
    {
        return Err(format!("`{project}` is not a project id"));
    }
    update_in(&base()?.join(project), add, clear, now())
}

fn update_in(
    dir: &Path,
    add: &[Notice],
    clear: &[Notice],
    notified: i64,
) -> Result<Vec<Data>, String> {
    for notice in clear {
        match fs::remove_file(dir.join(file_name(notice))) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                return Err(format!(
                    "cannot clear pending handler `{}`: {error}",
                    notice.name
                ));
            }
            _ => {}
        }
    }
    if !add.is_empty() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|error| format!("cannot create `{}`: {error}", dir.display()))?;
    }
    for notice in add {
        if notice.scope.contains('\n') || notice.name.contains('\n') {
            return Err(format!(
                "pending handler `{}` contains a line break",
                notice.name
            ));
        }
        let path = dir.join(file_name(notice));
        if path.exists() {
            continue;
        }
        let temporary = dir.join(format!(".{}.{}", file_name(notice), std::process::id()));
        let written = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)
            .and_then(|mut file| {
                file.write_all(
                    format!("{}\n{}\n{notified}\n", notice.scope, notice.name).as_bytes(),
                )?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&temporary, &path));
        if let Err(error) = written {
            let _ = fs::remove_file(&temporary);
            return Err(format!(
                "cannot remember pending handler `{}`: {error}",
                notice.name
            ));
        }
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("cannot read `{}`: {error}", dir.display())),
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(text) = fs::read_to_string(entry.path()) else {
            continue;
        };
        let mut lines = text.lines();
        if let (Some(scope), Some(name), Some(time)) = (lines.next(), lines.next(), lines.next()) {
            found.push((
                scope.to_owned(),
                name.to_owned(),
                time.parse::<i64>().unwrap_or(0),
            ));
        }
    }
    if found.is_empty() && add.is_empty() && !clear.is_empty() {
        let _ = fs::remove_dir(dir);
    }
    found.sort();
    Ok(found
        .into_iter()
        .map(|(scope, name, time)| {
            Data::Map(vec![
                ("scope".to_owned(), Data::Str(scope)),
                ("name".to_owned(), Data::Str(name)),
                ("notified".to_owned(), Data::Int(time)),
            ])
        })
        .collect())
}

fn file_name(notice: &Notice) -> String {
    let key = format!("{}\n{}", notice.scope, notice.name);
    digest(key.as_bytes()).chars().take(32).collect()
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        })
}

fn base() -> Result<PathBuf, String> {
    let root = fs::metadata("/proc/self").is_ok_and(|metadata| metadata.uid() == 0);
    if root {
        return Ok(PathBuf::from("/var/lib/ember/pending"));
    }
    if let Some(state) = std::env::var_os("XDG_STATE_HOME").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(state).join("ember/pending"));
    }
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| PathBuf::from(home).join(".local/state/ember/pending"))
        .ok_or_else(|| "neither XDG_STATE_HOME nor HOME is set".to_owned())
}

#[cfg(test)]
mod tests {
    use ember_protocol::{Data, Notice};

    use super::update_in;

    fn notice(scope: &str, name: &str) -> Notice {
        Notice {
            scope: scope.to_owned(),
            name: name.to_owned(),
        }
    }

    fn names(entries: &[Data]) -> Vec<(String, i64)> {
        entries
            .iter()
            .filter_map(|entry| match entry {
                Data::Map(fields) => {
                    let name = fields.iter().find(|(key, _)| key == "name")?;
                    let time = fields.iter().find(|(key, _)| key == "notified")?;
                    match (&name.1, &time.1) {
                        (Data::Str(name), Data::Int(time)) => Some((name.clone(), *time)),
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn pending_handlers_are_remembered_until_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("pending/p1");
        let restart = notice("role/nginx", "restart");
        let reload = notice("role/ssh", "reload");
        let found = update_in(&state, &[restart.clone(), reload.clone()], &[], 100).unwrap();
        assert_eq!(
            names(&found),
            [("restart".to_owned(), 100), ("reload".to_owned(), 100)]
        );
        let found = update_in(&state, std::slice::from_ref(&restart), &[], 200).unwrap();
        assert_eq!(names(&found).first(), Some(&("restart".to_owned(), 100)));
        let found = update_in(&state, &[], std::slice::from_ref(&restart), 300).unwrap();
        assert_eq!(names(&found), [("reload".to_owned(), 100)]);
        assert!(update_in(&state, &[], &[reload], 0).unwrap().is_empty());
        assert!(!state.exists());
        assert!(
            update_in(&dir.path().join("never"), &[], &[restart], 0)
                .unwrap()
                .is_empty()
        );
        let broken = notice("role/x", "two\nlines");
        assert!(update_in(&state, &[broken], &[], 0).is_err());
    }
}
