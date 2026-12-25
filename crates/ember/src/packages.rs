use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use ember_model::{Error, Node};
use ember_package::{
    CODE, Declaration, Declared, LOCK, Lock, Locked, MANIFEST, Package, Packages, Remote,
};

use crate::external::store;
use crate::show;

const MANIFEST_LIMIT: u64 = 1024 * 1024;
const CODE_LIMIT: u64 = 64 * 1024 * 1024;

pub fn load(root: &Path, modules: &Node) -> Result<Packages, String> {
    let declared = ember_package::declarations(modules).map_err(|errors| joined(&errors))?;
    let lock = read_lock(root)?;
    let mut packages = Packages::default();
    let mut errors = Vec::new();
    for declaration in declared {
        let found = match &declaration.declared {
            Declared::Path(dir) => Package::local(root, dir).map_err(|errors| joined(&errors)),
            Declared::Remote(remote) => pinned(&declaration, remote, &lock),
        };
        match found {
            Ok(package) => packages.insert(declaration.namespace, package),
            Err(message) => errors.push(message),
        }
    }
    if errors.is_empty() {
        Ok(packages)
    } else {
        Err(errors.join("\n"))
    }
}

fn pinned(declaration: &Declaration, remote: &Remote, lock: &Lock) -> Result<Package, String> {
    let namespace = &declaration.namespace;
    let Some(locked) = lock.packages.get(namespace) else {
        return Err(Error::new(
            declaration.origin.clone(),
            format!("`modules.{namespace}` comes from a source, and {LOCK} has no pin for it"),
        )
        .hint("run `ember update` to fetch it and pin it")
        .to_string());
    };
    if locked.remote != *remote {
        return Err(Error::new(
            declaration.origin.clone(),
            format!(
                "ember.yml asks for {remote}, but {LOCK} pins {}",
                locked.remote
            ),
        )
        .hint(format!(
            "run `ember update {namespace}` to fetch and pin {remote}"
        ))
        .to_string());
    }
    let manifest = cached(remote, MANIFEST, &locked.manifest, namespace)?;
    let code = cached(remote, CODE, &locked.code, namespace)?;
    let text = std::fs::read_to_string(&manifest)
        .map_err(|error| format!("cannot read `{}`: {error}", manifest.display()))?;
    Package::fetched(remote, &text, code).map_err(|errors| joined(&errors))
}

fn cached(remote: &Remote, file: &str, hash: &str, namespace: &str) -> Result<PathBuf, String> {
    let dir = ember_modules::cache("packages")?;
    let path = dir.join(hash);
    if std::fs::read(&path).is_ok_and(|bytes| ember_wasm::hash(&bytes) == hash) {
        return Ok(path);
    }
    let url = remote.url(file);
    let bytes = download(&url, file)?;
    let found = ember_wasm::hash(&bytes);
    if found != hash {
        return Err(format!(
            "`{url}` does not match {LOCK}: its sha256 is {found}, the pin is {hash}\n  hint: if the package's author republished {remote} on purpose, `ember update {namespace}` pins the new files"
        ));
    }
    store(&dir, &path, &bytes)?;
    Ok(path)
}

fn download(url: &str, file: &str) -> Result<Vec<u8>, String> {
    let limit = if file == CODE {
        CODE_LIMIT
    } else {
        MANIFEST_LIMIT
    };
    let ca = std::env::var("SSL_CERT_FILE").ok();
    ember_modules::download(url, ca.as_deref(), limit)
}

fn read_lock(root: &Path) -> Result<Lock, String> {
    let path = root.join(LOCK);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Lock::default()),
        Err(error) => return Err(format!("cannot read `{}`: {error}", path.display())),
    };
    let node =
        ember_yaml::load(&text, &path.display().to_string()).map_err(|error| error.to_string())?;
    Lock::parse(&node).map_err(|error| error.to_string())
}

struct Fetched {
    locked: Locked,
    manifest: Vec<u8>,
    code: Vec<u8>,
    package: Package,
}

fn fetch(remote: &Remote) -> Result<Fetched, String> {
    let manifest = download(&remote.url(MANIFEST), MANIFEST)?;
    let code = download(&remote.url(CODE), CODE)?;
    let text = String::from_utf8(manifest.clone())
        .map_err(|_| format!("`{}` is not text", remote.url(MANIFEST)))?;
    let package =
        Package::fetched(remote, &text, PathBuf::new()).map_err(|errors| joined(&errors))?;
    Ok(Fetched {
        locked: Locked {
            remote: remote.clone(),
            manifest: ember_wasm::hash(&manifest),
            code: ember_wasm::hash(&code),
        },
        manifest,
        code,
        package,
    })
}

fn previous(locked: &Locked) -> Option<Package> {
    let dir = ember_modules::cache("packages").ok()?;
    let text = std::fs::read_to_string(dir.join(&locked.manifest)).ok()?;
    Package::fetched(&locked.remote, &text, PathBuf::new()).ok()
}

pub enum Moved {
    New(Remote),
    Republished(Remote),
    Version {
        source: String,
        from: String,
        to: String,
    },
    Source {
        from: Remote,
        to: Remote,
    },
    Dropped(Remote),
}

pub struct Pin {
    pub namespace: String,
    pub moved: Moved,
    pub added: Vec<(String, String)>,
    pub removed: Vec<(String, String)>,
    pub uncached: bool,
}

fn pin(namespace: &str, old: Option<&Locked>, fetched: &Fetched) -> Pin {
    let remote = &fetched.locked.remote;
    let moved = match old {
        None => Moved::New(remote.clone()),
        Some(old) if old.remote == *remote => Moved::Republished(remote.clone()),
        Some(old) if old.remote.source == remote.source => Moved::Version {
            source: remote.source.clone(),
            from: old.remote.version.clone(),
            to: remote.version.clone(),
        },
        Some(old) => Moved::Source {
            from: old.remote.clone(),
            to: remote.clone(),
        },
    };
    let previous = old.map(previous);
    let before = match &previous {
        Some(Some(package)) => ember_package::grants(&package.manifest),
        _ => BTreeSet::new(),
    };
    let new = ember_package::grants(&fetched.package.manifest);
    Pin {
        namespace: namespace.to_owned(),
        moved,
        added: new.difference(&before).cloned().collect(),
        removed: before.difference(&new).cloned().collect(),
        uncached: matches!(previous, Some(None)),
    }
}

pub fn update(root: &Path, names: &[String]) -> Result<Vec<String>, String> {
    let modules = crate::project::modules(root)?;
    let declared = ember_package::declarations(&modules).map_err(|errors| joined(&errors))?;
    let remotes: Vec<(String, Remote)> = declared
        .into_iter()
        .filter_map(|declaration| match declaration.declared {
            Declared::Remote(remote) => Some((declaration.namespace, remote)),
            Declared::Path(_) => None,
        })
        .collect();
    for name in names {
        if !remotes.iter().any(|(namespace, _)| namespace == name) {
            let known: Vec<&str> = remotes
                .iter()
                .map(|(namespace, _)| namespace.as_str())
                .collect();
            let hint = if known.is_empty() {
                "no package in ember.yml has a `source`".to_owned()
            } else {
                format!("the packages with a source are {}", known.join(", "))
            };
            return Err(format!(
                "`{name}` is not a package with a `source` in ember.yml\n  hint: {hint}"
            ));
        }
    }
    let old = read_lock(root)?;
    let mut new = old.clone();
    let mut pins = Vec::new();
    if names.is_empty() {
        for (namespace, locked) in &old.packages {
            if !remotes.iter().any(|(known, _)| known == namespace) {
                new.packages.remove(namespace);
                pins.push(Pin {
                    namespace: namespace.clone(),
                    moved: Moved::Dropped(locked.remote.clone()),
                    added: Vec::new(),
                    removed: Vec::new(),
                    uncached: false,
                });
            }
        }
    }
    let mut fetched = Vec::new();
    for (namespace, remote) in &remotes {
        if !names.is_empty() && !names.contains(namespace) {
            continue;
        }
        let found = fetch(remote)?;
        let pinned = old.packages.get(namespace);
        if pinned == Some(&found.locked) {
            continue;
        }
        pins.push(pin(namespace, pinned, &found));
        new.packages.insert(namespace.clone(), found.locked.clone());
        fetched.push(found);
    }
    if new == old {
        return Ok(vec![format!("{LOCK} is up to date")]);
    }
    show::pins(&pins);
    if !show::write_lock(LOCK) {
        return Ok(vec![format!("{LOCK} was left as it was")]);
    }
    let dir = ember_modules::cache("packages")?;
    for found in &fetched {
        store(&dir, &dir.join(&found.locked.manifest), &found.manifest)?;
        store(&dir, &dir.join(&found.locked.code), &found.code)?;
    }
    store(root, &root.join(LOCK), new.text().as_bytes())?;
    Ok(vec![format!("wrote {LOCK}")])
}

fn joined(errors: &[Error]) -> String {
    errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn docs(dir: &Path, check: bool) -> Result<Vec<String>, String> {
    let manifest = ember_package::load(dir, dir).map_err(|errors| {
        errors
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\nerror: ")
    })?;
    let missing = ember_package::docs::missing(&manifest);
    if !missing.is_empty() {
        return Err(format!(
            "{} needs a description in module.yml: {}",
            dir.display(),
            missing.join(", ")
        ));
    }
    let path = dir.join("README.md");
    let readme = std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
    let updated = ember_package::docs::update(&readme, &manifest)
        .map_err(|message| format!("{}: {message}", path.display()))?;
    if updated == readme {
        return Ok(vec![format!("{} is up to date", path.display())]);
    }
    if check {
        return Err(format!(
            "{} is out of date; run `ember package docs {}`",
            path.display(),
            dir.display()
        ));
    }
    std::fs::write(&path, updated)
        .map_err(|error| format!("cannot write `{}`: {error}", path.display()))?;
    Ok(vec![format!("updated {}", path.display())])
}
