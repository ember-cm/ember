use std::collections::BTreeMap;
use std::fmt;

use ember_model::{Error, Node, Origin, Value};

pub const LOCK: &str = "ember.lock";
const SHA256: &str = "sha256:";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub source: String,
    pub version: String,
}

impl Remote {
    pub fn url(&self, file: &str) -> String {
        let Some(path) = self.source.strip_prefix("github.com/") else {
            return format!("{}/{}/{file}", self.source, self.version);
        };
        let version = &self.version;
        match path.splitn(3, '/').collect::<Vec<_>>().as_slice() {
            [owner, repo, package] => format!(
                "https://github.com/{owner}/{repo}/releases/download/{package}-v{version}/{file}"
            ),
            _ => format!("https://github.com/{path}/releases/download/v{version}/{file}"),
        }
    }
}

impl fmt::Display for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.source, self.version)
    }
}

pub fn remote(source: &Node, version: &Node, shown: &str) -> Result<Remote, Error> {
    let Value::Str(source_text) = &source.value else {
        return Err(Error::new(
            source.origin.clone(),
            format!("`{shown}.source` must be text"),
        ));
    };
    let Value::Str(version_text) = &version.value else {
        return Err(Error::new(
            version.origin.clone(),
            format!("`{shown}.version` must be text such as `0.1.2`"),
        )
        .hint("quote it, so YAML does not read it as a number"));
    };
    if !source_ok(source_text) {
        return Err(Error::new(
            source.origin.clone(),
            format!(
                "`{shown}.source` must be `github.com/<owner>/<repo>`, `github.com/<owner>/<repo>/<package>` or an `https://` address"
            ),
        ));
    }
    if !version_ok(version_text) {
        return Err(Error::new(
            version.origin.clone(),
            format!(
                "`{shown}.version` must be an exact version such as `0.1.2`, not `{version_text}`"
            ),
        ));
    }
    Ok(Remote {
        source: source_text.trim_end_matches('/').to_owned(),
        version: version_text.clone(),
    })
}

fn source_ok(text: &str) -> bool {
    let plain = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    };
    if let Some(repo) = text.strip_prefix("github.com/") {
        let parts: Vec<&str> = repo.split('/').collect();
        return (parts.len() == 2 || parts.len() == 3) && parts.iter().all(|part| plain(part));
    }
    text.strip_prefix("https://").is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .bytes()
                .all(|byte| byte.is_ascii_graphic() && !b"\"\\?#".contains(&byte))
    })
}

fn version_ok(text: &str) -> bool {
    let (core, pre) = text.split_once('-').unwrap_or((text, "1"));
    let numbers: Vec<&str> = core.split('.').collect();
    numbers.len() == 3
        && numbers
            .iter()
            .all(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
        && !pre.is_empty()
        && pre
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Locked {
    pub remote: Remote,
    pub manifest: String,
    pub code: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lock {
    pub packages: BTreeMap<String, Locked>,
}

impl Lock {
    pub fn parse(node: &Node) -> Result<Self, Error> {
        let mut lock = Self::default();
        let entries = match &node.value {
            Value::Null => return Ok(lock),
            Value::Map(entries) => entries,
            _ => return Err(broken(&node.origin, "it must be a map of namespaces")),
        };
        for (namespace, entry) in entries {
            let Value::Map(fields) = &entry.value else {
                return Err(broken(
                    &entry.origin,
                    &format!("`{namespace}` must be a map"),
                ));
            };
            let text = |key: &str| match fields.get(key).map(|node| &node.value) {
                Some(Value::Str(text)) => Ok(text.clone()),
                _ => Err(broken(
                    &entry.origin,
                    &format!("`{namespace}.{key}` is missing"),
                )),
            };
            let hash = |key: &str| {
                let found = text(key)?;
                found
                    .strip_prefix(SHA256)
                    .filter(|hex| {
                        hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        broken(
                            &entry.origin,
                            &format!("`{namespace}.{key}` must be a sha256"),
                        )
                    })
            };
            lock.packages.insert(
                namespace.clone(),
                Locked {
                    remote: Remote {
                        source: text("source")?,
                        version: text("version")?,
                    },
                    manifest: hash("manifest")?,
                    code: hash("code")?,
                },
            );
        }
        Ok(lock)
    }

    pub fn text(&self) -> String {
        let mut out = String::from(
            "# Written by `ember update`: the packages ember.yml takes from a source, pinned by hash.\n",
        );
        for (namespace, locked) in &self.packages {
            out.push_str(&format!(
                "{namespace}:\n  source: \"{}\"\n  version: \"{}\"\n  manifest: {SHA256}{}\n  code: {SHA256}{}\n",
                locked.remote.source, locked.remote.version, locked.manifest, locked.code
            ));
        }
        out
    }
}

fn broken(origin: &Origin, detail: &str) -> Error {
    Error::new(origin.clone(), format!("{LOCK} is damaged: {detail}"))
        .hint("`ember update` writes it again")
}
