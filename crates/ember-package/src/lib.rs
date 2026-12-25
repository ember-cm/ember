//! External module packages: manifests, argument checks and capabilities.

mod capability;
pub mod docs;
mod kind;
mod source;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ember_model::{Error, Node, Origin, Shape, Value, closest};

pub use capability::{Capabilities, Pattern, Piece};
pub use kind::{Arg, Kind, Need};
pub use source::{LOCK, Lock, Locked, Remote};

pub const MANIFEST: &str = "module.yml";
pub const CODE: &str = "module.wasm";
pub const INTERFACES: &[i64] = &[1];

const RESERVED: &[&str] = &[
    "changed",
    "failed",
    "skipped",
    "skip_reason",
    "msg",
    "attempts",
    "results",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub package: String,
    pub version: String,
    pub interface: i64,
    pub description: Option<String>,
    pub modules: BTreeMap<String, Arc<Module>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Module {
    pub name: String,
    pub description: Option<String>,
    pub args: Vec<(String, Arg)>,
    pub result: Vec<(String, Arg)>,
    pub capabilities: Capabilities,
}

impl Module {
    pub fn check(&self, shown: &str, args: &Node) -> Result<Node, Error> {
        kind::check_args(&self.args, args, shown, "argument")
    }

    pub fn shape(&self) -> Vec<(String, Shape)> {
        self.result
            .iter()
            .map(|(name, field)| (name.clone(), field.kind.shape()))
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    pub shown: String,
    pub code: PathBuf,
    pub manifest: Manifest,
}

impl Package {
    pub fn local(root: &Path, dir: &Path) -> Result<Self, Vec<Error>> {
        let manifest = load(&root.join(dir), dir)?;
        Ok(Self {
            shown: dir.display().to_string(),
            code: root.join(dir).join(CODE),
            manifest,
        })
    }

    pub fn fetched(remote: &Remote, manifest: &str, code: PathBuf) -> Result<Self, Vec<Error>> {
        let shown = remote.to_string();
        let display = format!("{shown}/{MANIFEST}");
        let node = ember_yaml::load(manifest, &display).map_err(|error| vec![error])?;
        let manifest = self::manifest(&node)?;
        if manifest.version != remote.version {
            return Err(vec![
                Error::new(
                    node.origin,
                    format!(
                        "the package says it is version {}, but ember.yml asks for {}",
                        manifest.version, remote.version
                    ),
                )
                .hint("the release files do not belong to this version; tell the package's author"),
            ]);
        }
        Ok(Self {
            manifest,
            shown,
            code,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Declared {
    Path(PathBuf),
    Remote(Remote),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declaration {
    pub namespace: String,
    pub declared: Declared,
    pub origin: Origin,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub module: Arc<Module>,
    pub code: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Packages {
    by_namespace: BTreeMap<String, Package>,
}

pub fn grants(manifest: &Manifest) -> std::collections::BTreeSet<(String, String)> {
    manifest
        .modules
        .iter()
        .flat_map(|(name, module)| {
            module
                .capabilities
                .shown()
                .into_iter()
                .map(move |grant| (name.clone(), grant))
        })
        .collect()
}

pub fn declarations(node: &Node) -> Result<Vec<Declaration>, Vec<Error>> {
    let entries = match &node.value {
        Value::Null => return Ok(Vec::new()),
        Value::Map(entries) => entries,
        _ => {
            return Err(vec![
                Error::new(
                    node.origin.clone(),
                    "`modules` must be a map of namespaces to packages",
                )
                .hint("for example `mysql: {path: modules/mysql}`"),
            ]);
        }
    };
    let mut found = Vec::new();
    let mut errors = Vec::new();
    for (namespace, entry) in entries {
        match declaration(namespace, entry) {
            Ok(declared) => found.push(Declaration {
                namespace: namespace.clone(),
                declared,
                origin: entry.origin.clone(),
            }),
            Err(error) => errors.push(error),
        }
    }
    if errors.is_empty() {
        Ok(found)
    } else {
        Err(errors)
    }
}

impl Packages {
    pub fn insert(&mut self, namespace: String, package: Package) {
        self.by_namespace.insert(namespace, package);
    }

    pub fn is_empty(&self) -> bool {
        self.by_namespace.is_empty()
    }

    pub fn resolve(&self, name: &str, origin: &Origin) -> Result<Found, Error> {
        let (namespace, module) = name.split_once('.').unwrap_or((name, ""));
        let Some(found) = self.by_namespace.get(namespace) else {
            let error = Error::new(
                origin.clone(),
                format!("module `{name}` is external, and no package is set up as `{namespace}`"),
            );
            let known: Vec<&str> = self.by_namespace.keys().map(String::as_str).collect();
            return Err(match closest(namespace, &known) {
                Some(near) => error.hint(format!("did you mean `{near}.{module}`?")),
                None => error.hint(format!(
                    "add it to ember.yml, for example `modules: {{{namespace}: {{path: modules/{namespace}}}}}`"
                )),
            });
        };
        if let Some(module) = found.manifest.modules.get(module) {
            return Ok(Found {
                module: Arc::clone(module),
                code: found.code.clone(),
            });
        }
        let names: Vec<&str> = found.manifest.modules.keys().map(String::as_str).collect();
        let error = Error::new(
            origin.clone(),
            format!(
                "package `{}` ({}) has no module `{module}`",
                found.manifest.package, found.shown
            ),
        );
        Err(match closest(module, &names) {
            Some(near) => error.hint(format!("did you mean `{namespace}.{near}`?")),
            None => error.hint(format!("its modules are {}", names.join(", "))),
        })
    }
}

fn declaration(namespace: &str, node: &Node) -> Result<Declared, Error> {
    ident(namespace, &node.origin, "a namespace")?;
    let Value::Map(entries) = &node.value else {
        return Err(Error::new(
            node.origin.clone(),
            format!("`modules.{namespace}` must be a map such as `{{path: modules/{namespace}}}`"),
        ));
    };
    let shown = format!("modules.{namespace}");
    kind::known_keys(entries, &shown, &["path", "source", "version"])?;
    match (
        entries.get("path"),
        entries.get("source"),
        entries.get("version"),
    ) {
        (Some(path), None, None) => local_dir(path, &shown).map(Declared::Path),
        (None, Some(source), Some(version)) => {
            source::remote(source, version, &shown).map(Declared::Remote)
        }
        (None, Some(source), None) => Err(Error::new(
            source.origin.clone(),
            format!("`{shown}` needs an exact `version` with its `source`"),
        )
        .hint("for example `version: 0.1.2`")),
        (Some(path), Some(_), _) => Err(Error::new(
            path.origin.clone(),
            format!("`{shown}` takes either `path` or `source`, not both"),
        )),
        (Some(_) | None, None, Some(version)) => Err(Error::new(
            version.origin.clone(),
            "`version` only applies to `source`",
        )),
        (None, None, None) => Err(Error::new(
            node.origin.clone(),
            format!("`{shown}` needs `path` or `source`"),
        )),
    }
}

fn local_dir(path: &Node, shown: &str) -> Result<PathBuf, Error> {
    let Value::Str(text) = &path.value else {
        return Err(Error::new(
            path.origin.clone(),
            format!("`{shown}.path` must be text"),
        ));
    };
    let relative = PathBuf::from(text);
    let leaves = relative.components().any(|part| {
        !matches!(
            part,
            std::path::Component::Normal(_) | std::path::Component::CurDir
        )
    });
    if leaves {
        return Err(Error::new(
            path.origin.clone(),
            format!("`{shown}.path` must be a directory inside the project, not `{text}`"),
        )
        .hint("the project must work from any checkout, so keep packages inside it"));
    }
    Ok(relative)
}

pub fn load(dir: &Path, shown: &Path) -> Result<Manifest, Vec<Error>> {
    let path = dir.join(MANIFEST);
    let display = shown.join(MANIFEST).display().to_string();
    let text = std::fs::read_to_string(&path).map_err(|error| {
        vec![Error::new(
            Origin {
                file: Arc::from(display.as_str()),
                line: 0,
                column: 0,
            },
            format!("cannot read the package manifest: {error}"),
        )]
    })?;
    let node = ember_yaml::load(&text, &display).map_err(|error| vec![error])?;
    manifest(&node)
}

pub fn manifest(node: &Node) -> Result<Manifest, Vec<Error>> {
    let one = |error: Error| vec![error];
    let Value::Map(entries) = &node.value else {
        return Err(one(Error::new(
            node.origin.clone(),
            "a package manifest must be a map",
        )));
    };
    kind::known_keys(
        entries,
        "package manifest",
        &["package", "version", "interface", "description", "modules"],
    )
    .map_err(one)?;
    let field = |key: &str| {
        entries.get(key).ok_or_else(|| {
            vec![Error::new(
                node.origin.clone(),
                format!("the package manifest needs `{key}`"),
            )]
        })
    };
    let package = text(field("package")?, "package").map_err(one)?;
    ident(&package, &field("package")?.origin, "a package").map_err(one)?;
    let version_node = field("version")?;
    let version = text(version_node, "version").map_err(one)?;
    if !is_version(&version) {
        return Err(one(Error::new(
            version_node.origin.clone(),
            format!("`version` must look like `1.2.3`, not `{version}`"),
        )));
    }
    let interface_node = field("interface")?;
    let interface = match interface_node.value {
        Value::Int(number) if INTERFACES.contains(&number) => number,
        Value::Int(number) => {
            return Err(one(Error::new(
                interface_node.origin.clone(),
                format!(
                    "this package needs interface {number}, and this Ember supports interface {}",
                    list(INTERFACES)
                ),
            )
            .hint(
                "use a version of the package made for this Ember, or update Ember",
            )));
        }
        _ => {
            return Err(one(Error::new(
                interface_node.origin.clone(),
                "`interface` must be a whole number",
            )));
        }
    };
    let modules = modules(field("modules")?)?;
    let description = entries
        .get("description")
        .map(|found| kind::description(found, "package manifest"))
        .transpose()
        .map_err(one)?;
    Ok(Manifest {
        package,
        version,
        interface,
        description,
        modules,
    })
}

pub fn modules(node: &Node) -> Result<BTreeMap<String, Arc<Module>>, Vec<Error>> {
    let Value::Map(declared) = &node.value else {
        return Err(vec![Error::new(
            node.origin.clone(),
            "`modules` must be a map of module names",
        )]);
    };
    if declared.is_empty() {
        return Err(vec![Error::new(
            node.origin.clone(),
            "`modules` must not be empty",
        )]);
    }
    let mut modules = BTreeMap::new();
    let mut errors = Vec::new();
    for (name, spec) in declared {
        match module(name, spec) {
            Ok(found) => {
                modules.insert(name.clone(), Arc::new(found));
            }
            Err(error) => errors.push(error),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(modules)
}

fn module(name: &str, node: &Node) -> Result<Module, Error> {
    ident(name, &node.origin, "a module")?;
    let path = format!("modules.{name}");
    let empty = ember_model::Map::new();
    let entries = match &node.value {
        Value::Map(entries) => entries,
        Value::Null => &empty,
        _ => {
            return Err(Error::new(
                node.origin.clone(),
                format!("`{path}` must be a map"),
            ));
        }
    };
    kind::known_keys(
        entries,
        &path,
        &["description", "args", "result", "capabilities"],
    )?;
    let args = match entries.get("args") {
        Some(found) => kind::args(found, &format!("{path}.args"))?,
        None => Vec::new(),
    };
    let mut result = Vec::new();
    if let Some(found) = entries.get("result") {
        for (field, spec) in kind::args(found, &format!("{path}.result"))? {
            let origin = match &found.value {
                Value::Map(map) => map
                    .get(&field)
                    .map_or_else(|| found.origin.clone(), |node| node.origin.clone()),
                _ => found.origin.clone(),
            };
            if RESERVED.contains(&field.as_str()) {
                return Err(Error::new(
                    origin,
                    format!(
                        "`{field}` is set by Ember for every task and cannot be a result field"
                    ),
                ));
            }
            if spec.need != Need::Required || spec.secret {
                return Err(Error::new(
                    origin,
                    format!("result field `{field}` takes only a type"),
                ));
            }
            result.push((field, spec));
        }
    }
    let capabilities = capability::parse(
        entries.get("capabilities"),
        &args,
        &format!("{path}.capabilities"),
    )?;
    let description = entries
        .get("description")
        .map(|found| kind::description(found, &path))
        .transpose()?;
    Ok(Module {
        name: name.to_owned(),
        description,
        args,
        result,
        capabilities,
    })
}

fn text(node: &Node, key: &str) -> Result<String, Error> {
    match &node.value {
        Value::Str(text) => Ok(text.clone()),
        _ => Err(Error::new(node.origin.clone(), format!("`{key}` must be text")).hint("quote it")),
    }
}

pub(crate) fn ident(name: &str, origin: &Origin, what: &str) -> Result<(), Error> {
    let mut bytes = name.bytes();
    let first = bytes.next().is_some_and(|byte| byte.is_ascii_lowercase());
    if first && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Ok(());
    }
    Err(Error::new(
        origin.clone(),
        format!("`{name}` is not valid as {what} name"),
    )
    .hint("use lowercase letters, digits and `_`, starting with a letter"))
}

pub(crate) fn is_version(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

fn list(numbers: &[i64]) -> String {
    numbers
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests;
