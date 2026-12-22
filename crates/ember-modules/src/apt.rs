use ember_protocol::{Change, Text};
use std::fs;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use ember_model::{Error, Node, Value};
use ember_protocol::Data;
use serde::{Deserialize, Serialize};

use crate::args::{closest, text};
use crate::fetch::download;
use crate::http::{Client, no_roots_hint};
use crate::unpack::Download;
use crate::{Outcome, Stop, map};

pub const NAME: &str = "apt";
const ARGUMENTS: &[&str] = &[
    "name",
    "state",
    "update_cache",
    "cache_valid_time",
    "deb",
    "upgrade",
    "autoremove",
    "autoclean",
    "purge",
    "install_recommends",
    "dpkg_options",
];
const LATER: &[&str] = &[
    "default_release",
    "allow_downgrade",
    "allow_change_held_packages",
    "only_upgrade",
    "fail_on_autoremove",
    "policy_rc_d",
    "lock_timeout",
];
const DPKG_OPTIONS: &str = "force-confdef,force-confold";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    #[default]
    Present,
    Absent,
    Latest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Upgrade {
    Safe,
    Full,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub names: Vec<String>,
    pub state: State,
    pub update_cache: bool,
    pub cache_valid_time: Option<u64>,
    pub deb: Option<String>,
    pub upgrade: Option<Upgrade>,
    pub autoremove: bool,
    pub autoclean: bool,
    pub purge: bool,
    pub install_recommends: Option<bool>,
    pub dpkg_options: Vec<String>,
}

pub fn from_node(node: &Node) -> Result<Args, Error> {
    let Value::Map(entries) = &node.value else {
        return Err(Error::new(
            node.origin.clone(),
            "`apt` needs a map of arguments",
        ));
    };
    let mut args = Args {
        dpkg_options: DPKG_OPTIONS.split(',').map(str::to_owned).collect(),
        ..Args::default()
    };
    for (key, value) in entries {
        match key.as_str() {
            "name" => {
                let names = match &value.value {
                    Value::List(items) => items
                        .iter()
                        .map(|item| text(item, "name"))
                        .collect::<Result<Vec<_>, _>>()?,
                    _ => vec![text(value, "name")?],
                };
                for name in &names {
                    if name.is_empty()
                        || name.starts_with('-')
                        || name.contains(|c: char| c.is_whitespace() || c == ',')
                    {
                        return Err(Error::new(
                            value.origin.clone(),
                            format!("`{name}` is not a package name"),
                        )
                        .hint("list several packages as a YAML list"));
                    }
                }
                args.names = names;
            }
            "state" => {
                args.state = match text(value, "state")?.as_str() {
                    "present" => State::Present,
                    "absent" => State::Absent,
                    "latest" => State::Latest,
                    other => {
                        return Err(Error::new(
                            value.origin.clone(),
                            format!("`state` cannot be `{other}`"),
                        )
                        .hint("it is one of present, absent, latest"));
                    }
                };
            }
            "update_cache" => args.update_cache = flag(value, "update_cache")?,
            "cache_valid_time" => match value.value {
                Value::Int(seconds) if seconds >= 0 => {
                    args.cache_valid_time = u64::try_from(seconds).ok();
                }
                _ => {
                    return Err(Error::new(
                        value.origin.clone(),
                        "`cache_valid_time` must be a number of seconds",
                    ));
                }
            },
            "deb" => {
                let path = text(value, "deb")?;
                if path.starts_with("http://") {
                    return Err(Error::new(
                        value.origin.clone(),
                        "`deb` must use https, since a plain http download cannot be trusted",
                    )
                    .hint("or download it with `get_url` and a `checksum` first"));
                }
                if path.starts_with("https://") {
                    crate::fetch::url(value, "deb")?;
                } else if !path.starts_with('/') {
                    return Err(Error::new(
                        value.origin.clone(),
                        format!(
                            "`deb` must be an https address or an absolute path on the host, not `{path}`"
                        ),
                    ));
                }
                args.deb = Some(path);
            }
            "upgrade" => {
                args.upgrade = match &value.value {
                    Value::Bool(false) => None,
                    Value::Bool(true) => Some(Upgrade::Safe),
                    _ => match text(value, "upgrade")?.as_str() {
                        "no" => None,
                        "yes" | "safe" => Some(Upgrade::Safe),
                        "full" | "dist" => Some(Upgrade::Full),
                        other => {
                            return Err(Error::new(
                                value.origin.clone(),
                                format!("`upgrade` cannot be `{other}`"),
                            )
                            .hint("it is one of no, safe, full"));
                        }
                    },
                };
            }
            "autoremove" => args.autoremove = flag(value, "autoremove")?,
            "autoclean" => args.autoclean = flag(value, "autoclean")?,
            "purge" => args.purge = flag(value, "purge")?,
            "install_recommends" => {
                args.install_recommends = Some(flag(value, "install_recommends")?);
            }
            "dpkg_options" => {
                let options = text(value, "dpkg_options")?;
                args.dpkg_options = options
                    .split(',')
                    .map(str::trim)
                    .filter(|option| !option.is_empty())
                    .map(str::to_owned)
                    .collect();
                if let Some(bad) = args
                    .dpkg_options
                    .iter()
                    .find(|option| !option.starts_with("force-") || option.contains(' '))
                {
                    return Err(Error::new(
                        value.origin.clone(),
                        format!("`{bad}` is not a dpkg option such as `force-confold`"),
                    ));
                }
            }
            "force_apt_get" => {
                return Err(Error::new(
                    value.origin.clone(),
                    "`apt` has no argument `force_apt_get`",
                )
                .hint("Ember always uses apt-get; remove it"));
            }
            other if LATER.contains(&other) => {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("`{other}` is not supported yet"),
                ));
            }
            other => {
                let error = Error::new(
                    value.origin.clone(),
                    format!("`apt` has no argument `{other}`"),
                );
                return Err(match closest(other, ARGUMENTS) {
                    Some(near) => error.hint(format!("did you mean `{near}`?")),
                    None => error.hint(format!("its arguments are {}", ARGUMENTS.join(", "))),
                });
            }
        }
    }
    if args.names.is_empty()
        && args.deb.is_none()
        && !args.update_cache
        && args.upgrade.is_none()
        && !args.autoremove
        && !args.autoclean
    {
        return Err(Error::new(
            node.origin.clone(),
            "`apt` needs `name`, `deb`, `update_cache`, `upgrade`, `autoremove` or `autoclean`",
        ));
    }
    Ok(args)
}

fn flag(node: &Node, path: &str) -> Result<bool, Error> {
    match node.value {
        Value::Bool(flag) => Ok(flag),
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{path}` must be true or false"),
        )),
    }
}

#[derive(Debug, Default)]
pub(crate) struct Lists {
    updated: bool,
}

pub(crate) fn run(args: &Args, mut lists: Option<&mut Lists>) -> Result<Outcome, Stop> {
    let check = lists.is_some();
    let mut changes = Vec::new();
    let mut changed = false;
    let mut cache_updated = false;
    if args.update_cache && cache_is_old(args.cache_valid_time) {
        match lists.as_deref_mut() {
            Some(lists) => lists.updated = true,
            None => {
                apt_get(&["update"], args)?;
                cache_updated = true;
            }
        }
        changes.push(Change::update("update", "the package lists"));
    }
    let unsure = match lists {
        Some(lists) if lists.updated => Some("the package lists would be updated first"),
        Some(_) if !has_lists(Path::new("/")) => Some("the host has no package lists yet"),
        _ => None,
    };
    let simulate = |command: &[&str]| -> Result<Vec<Change>, Stop> {
        simulate(command, args).map_err(|message| match unsure {
            Some(reason) if missing_package(&message) => Stop::Unknown(
                Text::new()
                    .plain(reason)
                    .plain(", so the packages cannot be checked"),
            ),
            _ => Stop::Error(message),
        })
    };
    let downloaded = args.deb.as_deref().map(local_deb).transpose()?;
    if let Some((path, _)) = &downloaded {
        let path = path.as_str();
        let fields = program("dpkg-deb", &["-f", path, "Package", "Version"])?;
        let field = |key: &str| {
            fields
                .lines()
                .find_map(|line| line.strip_prefix(key)?.strip_prefix(": "))
                .unwrap_or_default()
                .to_owned()
        };
        let (package, version) = (field("Package"), field("Version"));
        let installed = installed(std::slice::from_ref(&package))?;
        if installed.first().and_then(|(_, found)| found.as_deref()) != Some(version.as_str()) {
            let planned = simulate(&["install", path])?;
            if !planned.is_empty() {
                if !check {
                    apt_get(&["install", path], args)?;
                }
                changes.extend(planned);
                changed = true;
            }
        }
    }
    if !args.names.is_empty() {
        let bare: Vec<String> = args
            .names
            .iter()
            .map(|name| name.split('=').next().unwrap_or(name).to_owned())
            .collect();
        let found = installed(&bare)?;
        let wanted: Vec<&str> = args
            .names
            .iter()
            .zip(&found)
            .filter(|(name, (_, version))| match args.state {
                State::Present => match name.split_once('=') {
                    Some((_, pinned)) => version.as_deref() != Some(pinned),
                    None => version.is_none(),
                },
                State::Latest => true,
                State::Absent => version.is_some(),
            })
            .map(|(name, _)| name.as_str())
            .collect();
        if !wanted.is_empty() {
            let verb = match args.state {
                State::Absent if args.purge => "purge",
                State::Absent => "remove",
                _ => "install",
            };
            let mut command = vec![verb];
            command.extend(&wanted);
            let planned = simulate(&command)?;
            if !planned.is_empty() {
                if !check {
                    apt_get(&command, args)?;
                }
                changes.extend(planned);
                changed = true;
            }
        }
    }
    if let Some(upgrade) = args.upgrade {
        let verb = match upgrade {
            Upgrade::Safe => "upgrade",
            Upgrade::Full => "dist-upgrade",
        };
        let planned = simulate(&[verb])?;
        if !planned.is_empty() {
            if !check {
                apt_get(&[verb], args)?;
            }
            changes.extend(planned);
            changed = true;
        }
    }
    if args.autoremove {
        let command: &[&str] = if args.purge {
            &["autoremove", "--purge"]
        } else {
            &["autoremove"]
        };
        let planned = simulate(command)?;
        if !planned.is_empty() {
            if !check {
                apt_get(command, args)?;
            }
            changes.extend(planned);
            changed = true;
        }
    }
    if args.autoclean && !check {
        apt_get(&["autoclean"], args)?;
    }
    Ok(Outcome {
        changed,
        failed: false,
        skipped: None,
        changes,
        data: map(vec![("cache_updated", Data::Bool(cache_updated))]),
    })
}

static DOWNLOADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn local_deb(deb: &str) -> Result<(String, Option<Download>), String> {
    if !crate::http::https(deb) {
        return Ok((deb.to_owned(), None));
    }
    let dir = std::env::temp_dir().join(format!(
        ".ember-deb-{}-{}",
        std::process::id(),
        DOWNLOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|error| format!("cannot create `{}`: {error}", dir.display()))?;
    let guard = Download(dir.clone());
    let path = dir.join("package.deb");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|error| format!("cannot create `{}`: {error}", path.display()))?;
    let client = Client::new(30, None, true).map_err(|error| no_roots_hint(&error, None))?;
    download(&client, deb, deb, &mut file).map_err(|error| no_roots_hint(&error, None))?;
    Ok((path.display().to_string(), Some(guard)))
}

fn cache_is_old(valid: Option<u64>) -> bool {
    cache_is_old_in(valid, std::path::Path::new("/"))
}

fn has_lists(root: &std::path::Path) -> bool {
    fs::read_dir(root.join("var/lib/apt/lists")).is_ok_and(|entries| {
        entries.filter_map(Result::ok).any(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.ends_with("_Packages") || name.contains("_Packages.") || name.ends_with("Release")
        })
    })
}

fn cache_is_old_in(valid: Option<u64>, root: &std::path::Path) -> bool {
    let Some(valid) = valid.filter(|seconds| *seconds > 0) else {
        return true;
    };
    if !has_lists(root) {
        return true;
    }
    let stamp = [
        "var/lib/apt/periodic/update-success-stamp",
        "var/lib/apt/lists",
    ]
    .iter()
    .find_map(|path| {
        std::fs::metadata(root.join(path))
            .and_then(|meta| meta.modified())
            .ok()
    });
    stamp.is_none_or(|stamp| {
        SystemTime::now()
            .duration_since(stamp)
            .is_ok_and(|age| age > Duration::from_secs(valid))
    })
}

fn installed(names: &[String]) -> Result<Vec<(String, Option<String>)>, String> {
    let mut args = vec![
        "-W",
        "-f",
        "${Package}\t${db:Status-Abbrev}\t${Version}\n",
        "--",
    ];
    args.extend(names.iter().map(String::as_str));
    let output = Command::new("dpkg-query")
        .args(&args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run `dpkg-query`: {error}"))?;
    let text = String::from_utf8_lossy(&output.stdout);
    let mut rows: Vec<(String, String, String)> = Vec::new();
    for line in text.lines() {
        let mut parts = line.split('\t');
        if let (Some(package), Some(status), Some(version)) =
            (parts.next(), parts.next(), parts.next())
        {
            rows.push((package.to_owned(), status.to_owned(), version.to_owned()));
        }
    }
    Ok(names
        .iter()
        .map(|name| {
            let package = name.split(':').next().unwrap_or(name);
            let version = rows
                .iter()
                .find(|(found, status, _)| {
                    found == package && (status.starts_with("ii") || status.starts_with("hi"))
                })
                .map(|(_, _, version)| version.clone());
            (name.clone(), version)
        })
        .collect())
}

fn common(args: &Args) -> Vec<String> {
    let mut out = vec![
        "-q".to_owned(),
        "-y".to_owned(),
        "-o".to_owned(),
        "DPkg::Lock::Timeout=120".to_owned(),
    ];
    for option in &args.dpkg_options {
        out.push("-o".to_owned());
        out.push(format!("Dpkg::Options::=--{option}"));
    }
    match args.install_recommends {
        Some(true) => out.push("--install-recommends".to_owned()),
        Some(false) => out.push("--no-install-recommends".to_owned()),
        None => {}
    }
    out
}

fn missing_package(message: &str) -> bool {
    ["Unable to locate package", "has no installation candidate"]
        .iter()
        .any(|text| message.contains(text))
}

fn simulate(command: &[&str], args: &Args) -> Result<Vec<Change>, String> {
    let mut full = vec!["-s".to_owned()];
    full.extend(common(args));
    full.extend(command.iter().map(|part| (*part).to_owned()));
    let text = run_apt(&full)?;
    Ok(planned(&text))
}

fn apt_get(command: &[&str], args: &Args) -> Result<String, String> {
    let mut full = common(args);
    full.extend(command.iter().map(|part| (*part).to_owned()));
    run_apt(&full)
}

pub(crate) fn run_apt(args: &[String]) -> Result<String, String> {
    let output = Command::new("apt-get")
        .args(args)
        .env("DEBIAN_FRONTEND", "noninteractive")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run `apt-get`: {error}"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let errors = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<&str> = errors
        .lines()
        .filter(|line| line.starts_with("E:"))
        .map(|line| line.trim_start_matches("E:").trim())
        .collect();
    let shown = args
        .iter()
        .filter(|arg| !arg.starts_with('-') && !arg.contains("::"))
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
    let detail = if lines.is_empty() {
        errors.trim().to_owned()
    } else {
        lines.join("; ")
    };
    let mut message = format!("`apt-get {shown}` failed: {detail}");
    if ["are you root", "Permission denied"]
        .iter()
        .any(|text| errors.contains(text))
    {
        message.push_str(" (run the task with `become: true`)");
    }
    Err(message)
}

fn program(name: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(name)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run `{name}`: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "`{name}` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn planned(text: &str) -> Vec<Change> {
    text.lines()
        .filter_map(|line| {
            let (kind, rest) = line.split_once(' ')?;
            let mut words = rest.split_whitespace();
            let package = words.next()?;
            let rest: String = words.collect::<Vec<_>>().join(" ");
            let old = rest
                .strip_prefix('[')
                .and_then(|rest| rest.split_once(']'))
                .map(|(version, _)| version.to_owned());
            let new = rest
                .split_once('(')
                .and_then(|(_, rest)| rest.split_whitespace().next())
                .map(str::to_owned);
            Some(match (kind, old, new) {
                ("Inst", Some(old), Some(new)) => Change::update(
                    "upgrade",
                    Text::new().name(package).detail(format!("{old} -> {new}")),
                ),
                ("Inst", None, Some(new)) => {
                    Change::add("install", Text::new().name(package).detail(new))
                }
                ("Remv", Some(old), _) => {
                    Change::remove("remove", Text::new().name(package).detail(old))
                }
                ("Purg", Some(old), _) => {
                    Change::remove("purge", Text::new().name(package).detail(old))
                }
                ("Remv", None, _) => Change::remove("remove", Text::new().name(package)),
                ("Purg", None, _) => Change::remove("purge", Text::new().name(package)),
                _ => return None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use ember_model::{Node, Origin, Value};

    use super::{State, Upgrade, from_node, planned};

    fn node(yaml: &str) -> Node {
        ember_yaml::load(yaml, "t.yml").unwrap()
    }

    #[test]
    fn a_cache_without_package_lists_is_old() {
        let root = tempfile::tempdir().unwrap();
        let lists = root.path().join("var/lib/apt/lists");
        std::fs::create_dir_all(lists.join("partial")).unwrap();
        assert!(super::cache_is_old_in(Some(3600), root.path()));
        std::fs::write(
            lists.join("deb.debian.org_debian_dists_bookworm_main_binary-amd64_Packages.lz4"),
            "",
        )
        .unwrap();
        assert!(!super::cache_is_old_in(Some(3600), root.path()));
        assert!(super::cache_is_old_in(None, root.path()));
    }

    #[test]
    fn simulated_actions_become_readable_changes() {
        let text = "NOTE: This is only a simulation!\n\
Inst libfoo1 (1.2-1 Debian:12/stable [amd64])\n\
Inst nginx [1.22.1-9] (1.22.1-9+deb12u1 Debian-Security:12/stable-security [amd64])\n\
Conf libfoo1 (1.2-1 Debian:12/stable [amd64])\n\
Remv old-thing [0.9]\n\
Purg gone [2.0]\n";
        assert_eq!(
            planned(text),
            [
                "install `libfoo1` (1.2-1)",
                "upgrade `nginx` (1.22.1-9 -> 1.22.1-9+deb12u1)",
                "remove `old-thing` (0.9)",
                "purge `gone` (2.0)"
            ]
        );
    }

    #[test]
    fn arguments_are_checked() {
        let args = from_node(&node(
            "name: [nginx, 'curl=7.88.1-10']\nstate: latest\nupdate_cache: true\ncache_valid_time: 3600\nupgrade: dist\n",
        ))
        .unwrap();
        assert_eq!(args.names, ["nginx", "curl=7.88.1-10"]);
        assert_eq!(args.state, State::Latest);
        assert_eq!(args.cache_valid_time, Some(3600));
        assert_eq!(args.upgrade, Some(Upgrade::Full));
        assert_eq!(args.dpkg_options, ["force-confdef", "force-confold"]);
        let message = |yaml: &str| {
            let error = from_node(&node(yaml)).unwrap_err();
            format!(
                "{}: {} {}",
                error.origin,
                error.message,
                error.hint.unwrap_or_default()
            )
        };
        assert_eq!(
            message("name: 'nginx curl'\n"),
            "t.yml:1:7: `nginx curl` is not a package name list several packages as a YAML list"
        );
        assert_eq!(
            message("name: x\nforce_apt_get: true\n"),
            "t.yml:2:16: `apt` has no argument `force_apt_get` Ember always uses apt-get; remove it"
        );
        assert_eq!(
            message("name: x\nstate: installed\n"),
            "t.yml:2:8: `state` cannot be `installed` it is one of present, absent, latest"
        );
        assert_eq!(
            message("deb: pkg.deb\n"),
            "t.yml:1:6: `deb` must be an https address or an absolute path on the host, not `pkg.deb` "
        );
        assert!(message("deb: http://example.org/x.deb\n").contains("must use https"));
        assert_eq!(
            from_node(&node("deb: https://example.org/x.deb\n"))
                .unwrap()
                .deb
                .as_deref(),
            Some("https://example.org/x.deb")
        );
        let origin = Origin {
            file: std::sync::Arc::from("t.yml"),
            line: 1,
            column: 1,
        };
        let empty = Node {
            value: Value::Map(ember_model::Map::new()),
            tag: None,
            origin,
        };
        assert!(from_node(&empty).is_err());
    }
}
