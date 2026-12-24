use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use ember_model::{Node, Value};
use ember_package::Packages;

pub const FILE: &str = "ember.yml";

#[derive(Clone, Debug)]
pub struct Project {
    pub id: String,
    pub root: PathBuf,
    pub modules: Packages,
    pub secrets: Option<crate::secrets::Settings>,
}

pub fn find(playbook: &Path) -> Result<Project, String> {
    let start = playbook
        .canonicalize()
        .map_err(|error| format!("cannot read `{}`: {error}", playbook.display()))?;
    let root = locate(start.parent().unwrap_or(&start))?;
    load(&root)
}

pub fn here() -> Result<Project, String> {
    let dir = std::env::current_dir()
        .map_err(|error| format!("cannot read the current directory: {error}"))?;
    load(&locate(&dir)?)
}

pub fn replace(path: &Path, text: &str) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("cannot write `{}`: {error}", path.display());
    let fresh = path.with_extension("yml.new");
    let mut file = std::fs::File::create(&fresh).map_err(failed)?;
    file.write_all(text.as_bytes()).map_err(failed)?;
    file.sync_all().map_err(failed)?;
    std::fs::rename(&fresh, path).map_err(failed)
}

pub fn locate(start: &Path) -> Result<PathBuf, String> {
    start
        .ancestors()
        .find(|dir| dir.join(FILE).is_file())
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            format!(
                "no {FILE} in `{}` or any directory above it\n  hint: run `ember init` in the project's root directory and commit {FILE}",
                start.display()
            )
        })
}

pub fn modules(root: &Path) -> Result<Node, String> {
    let (node, map) = settings(root)?;
    Ok(map.get("modules").cloned().unwrap_or(Node {
        value: Value::Null,
        tag: None,
        origin: node.origin,
    }))
}

fn settings(root: &Path) -> Result<(Node, ember_model::Map), String> {
    let path = root.join(FILE);
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
    let shown = path.display().to_string();
    let node = ember_yaml::load(&text, &shown).map_err(|error| error.to_string())?;
    let Value::Map(map) = node.value.clone() else {
        return Err(format!(
            "{}: {FILE} must be a map with an `id`",
            node.origin
        ));
    };
    Ok((node, map))
}

fn load(root: &Path) -> Result<Project, String> {
    let (node, map) = settings(root)?;
    let mut id = None;
    let mut modules = Packages::default();
    let mut secrets = None;
    for (key, value) in map {
        if key == "modules" {
            modules = crate::packages::load(root, &value)?;
            continue;
        }
        if key == "secrets" {
            secrets = Some(crate::secrets::settings(&value)?);
            continue;
        }
        match (key.as_str(), value.value) {
            ("id", Value::Str(text)) if is_id(&text) => id = Some(text),
            ("id", _) => {
                return Err(format!(
                    "{}: `id` must be a UUID such as `{}`\n  hint: `ember init` writes a new {FILE}",
                    value.origin, "0b5a3c1e-7f2d-4e8a-9c41-2d6f8e0a7b13"
                ));
            }
            (other, _) => {
                return Err(format!(
                    "{}: unknown setting `{other}` in {FILE}",
                    value.origin
                ));
            }
        }
    }
    let id = id.ok_or_else(|| format!("{}: {FILE} has no `id`", node.origin))?;
    Ok(Project {
        id,
        root: root.to_path_buf(),
        modules,
        secrets,
    })
}

pub fn init(dir: &Path) -> Result<Vec<String>, String> {
    let path = dir.join(FILE);
    let id = new_id()?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::AlreadyExists => {
                format!("`{}` already exists", path.display())
            }
            _ => format!("cannot write `{}`: {error}", path.display()),
        })?;
    file.write_all(format!("id: {id}\n").as_bytes())
        .map_err(|error| format!("cannot write `{}`: {error}", path.display()))?;
    Ok(vec![
        format!("wrote {} with id {id}", path.display()),
        format!("commit {FILE}: every run of this project, from any machine, must use the same id"),
    ])
}

pub fn is_id(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && groups.iter().all(|group| {
            group
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
}

fn new_id() -> Result<String, String> {
    let mut bytes = [0_u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut random| random.read_exact(&mut bytes))
        .map_err(|error| format!("cannot read random bytes: {error}"))?;
    if let Some(byte) = bytes.get_mut(6) {
        *byte = (*byte & 0x0f) | 0x40;
    }
    if let Some(byte) = bytes.get_mut(8) {
        *byte = (*byte & 0x3f) | 0x80;
    }
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let part = |from: usize, to: usize| hex.get(from..to).unwrap_or_default().to_owned();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        part(0, 8),
        part(8, 12),
        part(12, 16),
        part(16, 20),
        part(20, 32)
    ))
}

#[cfg(test)]
mod tests {
    use super::{is_id, new_id};

    #[test]
    fn new_ids_are_well_formed_and_differ() {
        let first = new_id().unwrap();
        assert!(is_id(&first), "{first}");
        assert_eq!(first.chars().nth(14), Some('4'));
        assert_ne!(first, new_id().unwrap());
        assert!(!is_id("0B5A3C1E-7F2D-4E8A-9C41-2D6F8E0A7B13"));
        assert!(!is_id("project"));
    }
}
