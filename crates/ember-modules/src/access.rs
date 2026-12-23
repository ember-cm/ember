use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use crate::file::{Found, Meta, Overlay, look};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Denied {
    Failed(String),
    Unknown(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    Link,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub kind: Kind,
    pub mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub size: Option<u64>,
    pub target: Option<String>,
}

fn failed(what: &str, path: &Path, error: &std::io::Error) -> Denied {
    Denied::Failed(format!("cannot {what} `{}`: {error}", path.display()))
}

fn changed_earlier(path: &Path) -> Denied {
    Denied::Unknown(format!(
        "`{}` would be changed by an earlier task, so its content is not known in check mode",
        path.display()
    ))
}

pub fn read(path: &Path, overlay: Option<&Overlay>) -> Result<Option<Vec<u8>>, Denied> {
    if let Some(overlay) = overlay {
        match look(path, Some(overlay)).map_err(Denied::Failed)? {
            Found::Missing => return Ok(None),
            Found::File(_) if overlay.recorded(path) => return Err(changed_earlier(path)),
            _ => {}
        }
    }
    match fs::read(path) {
        Ok(content) => Ok(Some(content)),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(None)
        }
        Err(error) => Err(failed("read", path, &error)),
    }
}

pub fn stat(path: &Path, overlay: Option<&Overlay>) -> Result<Option<Info>, Denied> {
    let found = look(path, overlay).map_err(Denied::Failed)?;
    let recorded = overlay.is_some_and(|overlay| overlay.recorded(path));
    let size = if recorded {
        None
    } else {
        fs::symlink_metadata(path)
            .ok()
            .map(|metadata| metadata.size())
    };
    let info = |kind, meta: &Meta, target: Option<String>| Info {
        kind,
        mode: meta.mode,
        uid: meta.uid,
        gid: meta.gid,
        size,
        target,
    };
    Ok(match &found {
        Found::Missing => None,
        Found::File(meta) => Some(info(Kind::File, meta, None)),
        Found::Directory(meta) => Some(info(Kind::Directory, meta, None)),
        Found::Link(target, meta) => {
            Some(info(Kind::Link, meta, Some(target.display().to_string())))
        }
        Found::Other(meta) => Some(info(Kind::Other, meta, None)),
    })
}

pub fn write(
    path: &Path,
    content: &[u8],
    mode: Option<u32>,
    overlay: Option<&mut Overlay>,
) -> Result<(), Denied> {
    let parent = path.parent().unwrap_or(path);
    let existing = look(path, overlay.as_deref()).map_err(Denied::Failed)?;
    let kept = match &existing {
        Found::File(meta) => Meta {
            mode: mode.or(meta.mode),
            ..*meta
        },
        Found::Missing => Meta {
            mode: mode.or(Some(0o644)),
            ..Meta::created()
        },
        _ => {
            return Err(Denied::Failed(format!(
                "`{}` exists and is not a regular file",
                path.display()
            )));
        }
    };
    match look(parent, overlay.as_deref()).map_err(Denied::Failed)? {
        Found::Directory(_) => {}
        Found::Missing if overlay.is_some() => {
            return Err(Denied::Unknown(format!(
                "`{}` does not exist yet",
                parent.display()
            )));
        }
        _ => {
            return Err(Denied::Failed(format!(
                "`{}` is not a directory",
                parent.display()
            )));
        }
    }
    match overlay {
        Some(overlay) => {
            overlay.record(path, Found::File(kept), matches!(existing, Found::Missing));
            Ok(())
        }
        None => crate::copy::replace(path, content, kept, None).map_err(Denied::Failed),
    }
}

pub fn remove(path: &Path, overlay: Option<&mut Overlay>) -> Result<bool, Denied> {
    match look(path, overlay.as_deref()).map_err(Denied::Failed)? {
        Found::Missing => Ok(false),
        Found::Directory(_) => Err(Denied::Failed(format!(
            "`{}` is a directory, and only files are removed",
            path.display()
        ))),
        _ => match overlay {
            Some(overlay) => {
                overlay.record(path, Found::Missing, false);
                Ok(true)
            }
            None => fs::remove_file(path)
                .map(|()| true)
                .map_err(|error| failed("remove", path, &error)),
        },
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

pub fn run(argv: &[String], stdin: Option<&[u8]>) -> Result<Output, Denied> {
    crate::process::execute(argv, stdin)
        .map(|ran| Output {
            code: ran.code,
            stdout: ran.stdout,
            stderr: ran.stderr,
        })
        .map_err(Denied::Failed)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub fn api(
    socket: &str,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> Result<Response, Denied> {
    let exchange = crate::web::Exchange {
        socket,
        method,
        host: "localhost",
        path,
        headers,
        body: (!body.is_empty()).then_some(body),
        timeout: 60,
    };
    crate::web::exchange(&exchange, &format!("http://localhost{path}"), path)
        .map(|answer| Response {
            status: answer.status,
            headers: answer.headers,
            body: answer.body,
        })
        .map_err(Denied::Failed)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::{Denied, Kind, read, remove, stat, write};
    use crate::file::Overlay;

    #[test]
    fn apply_writes_reads_and_removes_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("conf");
        assert_eq!(read(&path, None).unwrap(), None);
        write(&path, b"one", Some(0o640), None).unwrap();
        assert_eq!(read(&path, None).unwrap(), Some(b"one".to_vec()));
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
        write(&path, b"two", None, None).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
        let info = stat(&path, None).unwrap().unwrap();
        assert_eq!((info.kind, info.size), (Kind::File, Some(3)));
        assert!(remove(&path, None).unwrap());
        assert!(!remove(&path, None).unwrap());
        assert!(matches!(remove(dir.path(), None), Err(Denied::Failed(_))));
    }

    #[test]
    fn check_mode_records_changes_without_touching_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("conf");
        std::fs::write(&path, "old").unwrap();
        let mut overlay = Overlay::default();
        write(&path, b"new", None, Some(&mut overlay)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        assert!(matches!(
            read(&path, Some(&overlay)),
            Err(Denied::Unknown(_))
        ));
        assert_eq!(stat(&path, Some(&overlay)).unwrap().unwrap().size, None);
        assert!(remove(&path, Some(&mut overlay)).unwrap());
        assert_eq!(read(&path, Some(&overlay)).unwrap(), None);
        assert!(path.exists());
        let nested = dir.path().join("missing/conf");
        assert!(matches!(
            write(&nested, b"x", None, Some(&mut overlay)),
            Err(Denied::Unknown(_))
        ));
        assert!(matches!(
            write(&nested, b"x", None, None),
            Err(Denied::Failed(_))
        ));
    }
}
