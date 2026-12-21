use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::PathBuf;

use crate::copy::digest;

pub fn update(add: &[String], clear: &[String]) -> Result<Vec<String>, String> {
    update_in(&dir()?, add, clear)
}

fn update_in(
    dir: &std::path::Path,
    add: &[String],
    clear: &[String],
) -> Result<Vec<String>, String> {
    for key in clear {
        match fs::remove_file(dir.join(file_name(key))) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                return Err(format!("cannot clear pending handler `{key}`: {error}"));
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
        for key in add {
            let path = dir.join(file_name(key));
            let temporary = dir.join(format!(".{}.{}", file_name(key), std::process::id()));
            let written = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&temporary)
                .and_then(|mut file| {
                    file.write_all(key.as_bytes())?;
                    file.sync_all()
                })
                .and_then(|()| fs::rename(&temporary, &path));
            if let Err(error) = written {
                let _ = fs::remove_file(&temporary);
                return Err(format!("cannot remember pending handler `{key}`: {error}"));
            }
        }
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("cannot read `{}`: {error}", dir.display())),
    };
    let mut keys = Vec::new();
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if let Ok(key) = fs::read_to_string(entry.path()) {
            keys.push(key);
        }
    }
    keys.sort();
    Ok(keys)
}

fn file_name(key: &str) -> String {
    digest(key.as_bytes()).chars().take(32).collect()
}

fn dir() -> Result<PathBuf, String> {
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
    use super::update_in;

    #[test]
    fn pending_handlers_are_remembered_until_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("ember/pending");
        let add = vec![
            "role/nginx/restart".to_owned(),
            "role/ssh/reload".to_owned(),
        ];
        assert_eq!(update_in(&state, &add, &[]).unwrap(), add);
        assert_eq!(update_in(&state, &[], &[]).unwrap(), add);
        let rest = update_in(&state, &[], &["role/nginx/restart".to_owned()]).unwrap();
        assert_eq!(rest, ["role/ssh/reload"]);
        assert!(update_in(&state, &[], &add).unwrap().is_empty());
        assert!(
            update_in(&dir.path().join("never"), &[], &add)
                .unwrap()
                .is_empty()
        );
    }
}
