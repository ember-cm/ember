use ember_protocol::{Change, Text};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use ember_model::{Error, Node, Value};
use ember_protocol::Data;
use serde::{Deserialize, Serialize};

use crate::args::{fields, text};
use crate::copy::replace;
use crate::file::Meta;
use crate::{Outcome, map};

pub const SYSCTL: &str = "sysctl";
pub const TIMEZONE: &str = "timezone";
pub const HOSTNAME: &str = "hostname";
const SYSCTL_FILE: &str = "/etc/sysctl.d/99-ember.conf";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SysctlArgs {
    pub name: String,
    pub value: Option<String>,
    pub present: bool,
    pub file: String,
    pub reload: bool,
    pub set: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimezoneArgs {
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostnameArgs {
    pub name: String,
}

fn flag(node: &Node, key: &str) -> Result<bool, Error> {
    match node.value {
        Value::Bool(flag) => Ok(flag),
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{key}` must be true or false"),
        )),
    }
}

pub fn sysctl_args(node: &Node) -> Result<SysctlArgs, Error> {
    let entries = fields(
        SYSCTL,
        node,
        &[
            "name",
            "value",
            "state",
            "sysctl_file",
            "reload",
            "sysctl_set",
        ],
    )?;
    let name_node = entries
        .get("name")
        .ok_or_else(|| Error::new(node.origin.clone(), "`sysctl` needs `name`"))?;
    let name = text(name_node, "name")?.replace('/', ".");
    let valid = !name.is_empty()
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
    if !valid {
        return Err(Error::new(
            name_node.origin.clone(),
            format!("`{name}` is not a kernel setting such as `vm.swappiness`"),
        ));
    }
    let mut args = SysctlArgs {
        name,
        value: None,
        present: true,
        file: SYSCTL_FILE.to_owned(),
        reload: true,
        set: false,
    };
    if let Some(value) = entries.get("value") {
        let shown = match &value.value {
            Value::Int(number) => number.to_string(),
            Value::Str(text) => text.split_whitespace().collect::<Vec<_>>().join(" "),
            _ => {
                return Err(Error::new(
                    value.origin.clone(),
                    "`value` must be text or a number",
                ));
            }
        };
        if shown.is_empty() || shown.contains('\n') {
            return Err(Error::new(value.origin.clone(), "`value` cannot be empty"));
        }
        args.value = Some(shown);
    }
    if let Some(state) = entries.get("state") {
        args.present = match text(state, "state")?.as_str() {
            "present" => true,
            "absent" => false,
            other => {
                return Err(Error::new(
                    state.origin.clone(),
                    format!("`state` cannot be `{other}`"),
                )
                .hint("it is one of present, absent"));
            }
        };
    }
    if args.present && args.value.is_none() {
        return Err(Error::new(node.origin.clone(), "`sysctl` needs `value`"));
    }
    if let Some(file) = entries.get("sysctl_file") {
        let path = text(file, "sysctl_file")?;
        if !path.starts_with('/') {
            return Err(Error::new(
                file.origin.clone(),
                format!("`sysctl_file` must be absolute, not `{path}`"),
            ));
        }
        args.file = path;
    }
    if let Some(value) = entries.get("reload") {
        args.reload = flag(value, "reload")?;
    }
    if let Some(value) = entries.get("sysctl_set") {
        args.set = flag(value, "sysctl_set")?;
    }
    Ok(args)
}

pub fn timezone_args(node: &Node) -> Result<TimezoneArgs, Error> {
    let entries = fields(TIMEZONE, node, &["name", "hwclock"])?;
    if let Some(hwclock) = entries.get("hwclock") {
        return Err(Error::new(
            hwclock.origin.clone(),
            "`hwclock` is not supported yet",
        ));
    }
    let name_node = entries
        .get("name")
        .ok_or_else(|| Error::new(node.origin.clone(), "`timezone` needs `name`"))?;
    let name = text(name_node, "name")?;
    let valid = !name.is_empty()
        && !name.starts_with('/')
        && !name
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'_' | b'-' | b'+'));
    if !valid {
        return Err(Error::new(
            name_node.origin.clone(),
            format!("`{name}` is not a timezone such as `Europe/Berlin`"),
        ));
    }
    Ok(TimezoneArgs { name })
}

pub fn hostname_args(node: &Node) -> Result<HostnameArgs, Error> {
    let entries = fields(HOSTNAME, node, &["name", "use"])?;
    if let Some(strategy) = entries.get("use") {
        return Err(Error::new(
            strategy.origin.clone(),
            "`use` is not needed: the name is written to /etc/hostname and the kernel",
        ));
    }
    let name_node = entries
        .get("name")
        .ok_or_else(|| Error::new(node.origin.clone(), "`hostname` needs `name`"))?;
    let name = text(name_node, "name")?;
    let valid = !name.is_empty()
        && name.len() <= 64
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        });
    if !valid {
        return Err(Error::new(
            name_node.origin.clone(),
            format!("`{name}` is not a valid host name"),
        )
        .hint("use letters, digits and `-`, in labels separated by `.`, at most 64 characters"));
    }
    Ok(HostnameArgs { name })
}

pub fn hostname(args: &HostnameArgs, check: bool) -> Result<Outcome, String> {
    hostname_in(args, check, Path::new("/"), &set_hostname)
}

fn set_hostname(name: &str) -> Result<(), String> {
    let failed = |detail: &str| {
        let message = format!("cannot set the running host name: {detail}");
        if detail.contains("not permitted") || detail.contains("Permission denied") {
            format!("{message} (run the task with `become: true`)")
        } else {
            message
        }
    };
    match std::process::Command::new("hostname")
        .arg(name)
        .stdin(std::process::Stdio::null())
        .output()
    {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => Err(failed(String::from_utf8_lossy(&output.stderr).trim())),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            fs::write("/proc/sys/kernel/hostname", name).map_err(|error| failed(&error.to_string()))
        }
        Err(error) => Err(failed(&error.to_string())),
    }
}

fn hostname_in(
    args: &HostnameArgs,
    check: bool,
    root: &Path,
    set_running: &dyn Fn(&str) -> Result<(), String>,
) -> Result<Outcome, String> {
    let file = root.join("etc/hostname");
    let kernel = root.join("proc/sys/kernel/hostname");
    let recorded = match fs::read_to_string(&file) {
        Ok(text) => Some(text.trim().to_owned()),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(format!("cannot read /etc/hostname: {error}")),
    };
    let running = fs::read_to_string(&kernel)
        .map(|text| text.trim().to_owned())
        .map_err(|error| format!("cannot read the running host name: {error}"))?;
    let mut changes = Vec::new();
    if recorded.as_deref() != Some(args.name.as_str()) {
        if !check {
            let meta = fs::metadata(&file).map_or(
                Meta {
                    uid: None,
                    gid: None,
                    mode: Some(0o644),
                },
                |meta| Meta {
                    uid: Some(meta.uid()),
                    gid: Some(meta.gid()),
                    mode: Some(meta.mode() & 0o7777),
                },
            );
            replace(&file, format!("{}\n", args.name).as_bytes(), meta, None)
                .map_err(|error| become_hint(&error))?;
        }
        changes.push(Change::update("write", {
            let text = Text::new()
                .name(&args.name)
                .plain(" to ")
                .path("/etc/hostname");
            match &recorded {
                Some(old) => text.detail(format!("was {old}")),
                None => text,
            }
        }));
    }
    if running != args.name {
        if !check {
            set_running(&args.name)?;
        }
        changes.push(Change::update(
            "set",
            Text::new()
                .plain("the running host name to ")
                .name(&args.name)
                .detail(format!("was {running}")),
        ));
    }
    Ok(Outcome {
        changed: !changes.is_empty(),
        failed: false,
        skipped: None,
        changes,
        data: map(vec![("name", Data::Str(args.name.clone()))]),
    })
}

pub fn sysctl(args: &SysctlArgs, check: bool) -> Result<Outcome, String> {
    sysctl_in(args, check, Path::new("/proc/sys"))
}

fn sysctl_in(args: &SysctlArgs, check: bool, proc: &Path) -> Result<Outcome, String> {
    let path = Path::new(&args.file);
    let (current, meta) = match fs::read_to_string(path) {
        Ok(text) => {
            let meta = fs::metadata(path).map(|meta| Meta {
                uid: Some(meta.uid()),
                gid: Some(meta.gid()),
                mode: Some(meta.mode() & 0o7777),
            });
            (Some(text), meta.ok())
        }
        Err(error) if error.kind() == ErrorKind::NotFound => (None, None),
        Err(error) => return Err(format!("cannot read `{}`: {error}", args.file)),
    };
    let text = current.clone().unwrap_or_default();
    let key = |line: &str| -> Option<String> {
        let line = line.trim().trim_start_matches('-').trim();
        if line.starts_with('#') || line.starts_with(';') {
            return None;
        }
        let (name, _) = line.split_once('=')?;
        Some(name.trim().replace('/', "."))
    };
    let wanted = args
        .value
        .as_ref()
        .map(|value| format!("{} = {value}", args.name));
    let mut lines: Vec<String> = Vec::new();
    let mut placed = false;
    for line in text.lines() {
        if key(line).as_deref() == Some(args.name.as_str()) {
            if let (Some(wanted), false, true) = (&wanted, placed, args.present) {
                let held = line.split_once('=').map(|(_, value)| words(value));
                let value = args.value.as_deref().map(words);
                lines.push(if held == value {
                    line.to_owned()
                } else {
                    wanted.clone()
                });
                placed = true;
            }
            continue;
        }
        lines.push(line.to_owned());
    }
    if let (Some(wanted), false, true) = (&wanted, placed, args.present) {
        lines.push(wanted.clone());
    }
    let mut next = lines.join("\n");
    if !next.is_empty() {
        next.push('\n');
    }
    let mut changes = Vec::new();
    let mut changed = false;
    let same = |a: &str, b: &str| {
        a.lines()
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .eq(b
                .lines()
                .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" ")))
    };
    let file_changed = !same(&text, &next) && (current.is_some() || args.present);
    if file_changed {
        if !check {
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir)
                    .map_err(|error| format!("cannot create `{}`: {error}", dir.display()))?;
            }
            let meta = meta.unwrap_or(Meta {
                uid: None,
                gid: None,
                mode: Some(0o644),
            });
            replace(path, next.as_bytes(), meta, None).map_err(|error| become_hint(&error))?;
        }
        changes.push(match &args.value {
            Some(value) if args.present => Change::update(
                "set",
                Text::new()
                    .name(&args.name)
                    .plain(" to ")
                    .name(value)
                    .plain(" in ")
                    .path(&args.file),
            ),
            _ => Change::remove(
                "remove",
                Text::new()
                    .name(&args.name)
                    .plain(" from ")
                    .path(&args.file),
            ),
        });
        changed = true;
    }
    if let (true, Some(value)) = (args.present, &args.value) {
        if (file_changed && args.reload) || args.set {
            let live = proc.join(args.name.replace('.', "/"));
            let now = fs::read_to_string(&live)
                .map_err(|_| format!("the kernel has no setting `{}`", args.name))?;
            let now = now.split_whitespace().collect::<Vec<_>>().join(" ");
            if now != value.split_whitespace().collect::<Vec<_>>().join(" ") {
                if !check {
                    fs::write(&live, value).map_err(|error| {
                        become_hint(&format!("cannot set `{}`: {error}", args.name))
                    })?;
                }
                changes.push(Change::update(
                    "apply",
                    Text::new()
                        .name(&args.name)
                        .plain(" = ")
                        .name(value)
                        .detail(format!("was {now}")),
                ));
                changed = true;
            }
        }
    }
    Ok(Outcome {
        changed,
        failed: false,
        skipped: None,
        changes,
        data: map(vec![("name", Data::Str(args.name.clone()))]),
    })
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn timezone(args: &TimezoneArgs, check: bool) -> Result<Outcome, String> {
    timezone_in(args, check, Path::new("/"))
}

fn timezone_in(args: &TimezoneArgs, check: bool, root: &Path) -> Result<Outcome, String> {
    let zones = root.join("usr/share/zoneinfo");
    let zone = zones.join(&args.name);
    if !zone.is_file() {
        return Err(format!(
            "unknown timezone `{}`: there is no {}",
            args.name,
            Path::new("/usr/share/zoneinfo").join(&args.name).display()
        ));
    }
    let localtime = root.join("etc/localtime");
    let current = fs::read_link(&localtime).ok().and_then(|target| {
        let target = target.display().to_string();
        target
            .split_once("zoneinfo/")
            .map(|(_, name)| name.to_owned())
    });
    let debian = root.join("etc/timezone");
    let recorded = fs::read_to_string(&debian)
        .ok()
        .map(|text| text.trim().to_owned());
    let mut changes = Vec::new();
    if current.as_deref() != Some(args.name.as_str()) {
        if !check {
            let target = PathBuf::from("/usr/share/zoneinfo").join(&args.name);
            let temporary =
                localtime.with_file_name(format!(".localtime.ember-{}", std::process::id()));
            let _ = fs::remove_file(&temporary);
            std::os::unix::fs::symlink(&target, &temporary)
                .and_then(|()| fs::rename(&temporary, &localtime))
                .map_err(|error| {
                    let _ = fs::remove_file(&temporary);
                    become_hint(&format!(
                        "cannot point /etc/localtime to {}: {error}",
                        target.display()
                    ))
                })?;
        }
        changes.push(Change::update(
            "set",
            Text::new()
                .plain("the timezone to ")
                .name(&args.name)
                .detail(format!("was {}", current.as_deref().unwrap_or("unset"))),
        ));
    }
    if recorded.as_ref().is_some_and(|name| *name != args.name) {
        if !check {
            let meta = Meta {
                uid: None,
                gid: None,
                mode: Some(0o644),
            };
            replace(&debian, format!("{}\n", args.name).as_bytes(), meta, None)
                .map_err(|error| become_hint(&error))?;
        }
        changes.push(Change::update(
            "write",
            Text::new()
                .name(&args.name)
                .plain(" to ")
                .path("/etc/timezone"),
        ));
    }
    Ok(Outcome {
        changed: !changes.is_empty(),
        failed: false,
        skipped: None,
        changes,
        data: map(vec![("name", Data::Str(args.name.clone()))]),
    })
}

fn become_hint(message: &str) -> String {
    if message.contains("Permission denied") {
        format!("{message} (run the task with `become: true`)")
    } else {
        message.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::{SysctlArgs, TimezoneArgs, sysctl_in, timezone_in};

    fn args(file: &std::path::Path, name: &str, value: &str) -> SysctlArgs {
        SysctlArgs {
            name: name.to_owned(),
            value: Some(value.to_owned()),
            present: true,
            file: file.display().to_string(),
            reload: true,
            set: false,
        }
    }

    #[test]
    fn sysctl_keeps_a_line_that_already_holds_the_value() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("99-hardening.conf");
        std::fs::write(&file, "net.ipv4.ip_forward=0\nvm.swappiness=10\n").unwrap();
        let proc = dir.path().join("proc");
        std::fs::create_dir_all(proc.join("vm")).unwrap();
        std::fs::write(proc.join("vm/swappiness"), "10\n").unwrap();
        let outcome = sysctl_in(&args(&file, "vm.swappiness", "10"), false, &proc).unwrap();
        assert!(!outcome.changed, "{:?}", outcome.changes);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "net.ipv4.ip_forward=0\nvm.swappiness=10\n"
        );
        let outcome = sysctl_in(&args(&file, "vm.swappiness", "20"), true, &proc).unwrap();
        assert!(outcome.changed);
    }

    #[test]
    fn sysctl_keeps_one_line_per_setting_and_applies_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("etc/99-test.conf");
        let proc = dir.path().join("proc");
        std::fs::create_dir_all(proc.join("vm")).unwrap();
        std::fs::create_dir_all(proc.join("net/ipv4")).unwrap();
        std::fs::write(proc.join("vm/swappiness"), "60\n").unwrap();
        std::fs::write(proc.join("net/ipv4/tcp_rmem"), "4096\t131072\t6291456\n").unwrap();
        let outcome = sysctl_in(&args(&file, "vm.swappiness", "10"), false, &proc).unwrap();
        assert!(outcome.changed);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "vm.swappiness = 10\n"
        );
        assert_eq!(
            std::fs::read_to_string(proc.join("vm/swappiness")).unwrap(),
            "10"
        );
        let again = sysctl_in(&args(&file, "vm.swappiness", "10"), false, &proc).unwrap();
        assert!(!again.changed);
        std::fs::write(&file, "# keep\nvm.swappiness=5\nvm.swappiness = 6\n").unwrap();
        let outcome = sysctl_in(&args(&file, "vm.swappiness", "10"), true, &proc).unwrap();
        assert_eq!(outcome.changes.len(), 1);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "# keep\nvm.swappiness=5\nvm.swappiness = 6\n"
        );
        sysctl_in(&args(&file, "vm.swappiness", "10"), false, &proc).unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "# keep\nvm.swappiness = 10\n"
        );
        let rmem = sysctl_in(
            &args(&file, "net.ipv4.tcp_rmem", "4096 131072  6291456"),
            false,
            &proc,
        )
        .unwrap();
        assert_eq!(
            rmem.changes,
            [format!(
                "set `net.ipv4.tcp_rmem` to `4096 131072  6291456` in {}",
                file.display()
            )]
        );
        let mut absent = args(&file, "vm.swappiness", "10");
        absent.present = false;
        sysctl_in(&absent, false, &proc).unwrap();
        assert!(
            !std::fs::read_to_string(&file)
                .unwrap()
                .contains("swappiness")
        );
        let error = sysctl_in(&args(&file, "vm.nothing", "1"), false, &proc).unwrap_err();
        assert_eq!(error, "the kernel has no setting `vm.nothing`");
    }

    #[test]
    fn hostname_writes_the_file_and_the_kernel() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("etc")).unwrap();
        std::fs::create_dir_all(root.path().join("proc/sys/kernel")).unwrap();
        std::fs::write(root.path().join("etc/hostname"), "debian\n").unwrap();
        std::fs::write(root.path().join("proc/sys/kernel/hostname"), "debian\n").unwrap();
        let args = super::HostnameArgs {
            name: "web-1".to_owned(),
        };
        let kernel = root.path().join("proc/sys/kernel/hostname");
        let set = |name: &str| std::fs::write(&kernel, name).map_err(|error| error.to_string());
        let checked = super::hostname_in(&args, true, root.path(), &set).unwrap();
        assert_eq!(
            checked.changes,
            [
                "write `web-1` to /etc/hostname (was debian)",
                "set the running host name to `web-1` (was debian)"
            ]
        );
        assert!(
            super::hostname_in(&args, false, root.path(), &set)
                .unwrap()
                .changed
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("etc/hostname")).unwrap(),
            "web-1\n"
        );
        assert!(
            !super::hostname_in(&args, false, root.path(), &set)
                .unwrap()
                .changed
        );
        for (name, ok) in [
            ("web-1.example.org", true),
            ("-bad", false),
            ("a_b", false),
            ("", false),
        ] {
            let node = ember_yaml::load(&format!("name: '{name}'\n"), "t.yml").unwrap();
            assert_eq!(super::hostname_args(&node).is_ok(), ok, "{name}");
        }
    }

    #[test]
    fn timezone_points_localtime_at_the_zone() {
        let root = tempfile::tempdir().unwrap();
        let zones = root.path().join("usr/share/zoneinfo/Europe");
        std::fs::create_dir_all(&zones).unwrap();
        std::fs::write(zones.join("Berlin"), "TZif").unwrap();
        std::fs::write(root.path().join("usr/share/zoneinfo/UTC"), "TZif").unwrap();
        std::fs::create_dir_all(root.path().join("etc")).unwrap();
        std::os::unix::fs::symlink("/usr/share/zoneinfo/UTC", root.path().join("etc/localtime"))
            .unwrap();
        std::fs::write(root.path().join("etc/timezone"), "UTC\n").unwrap();
        let berlin = TimezoneArgs {
            name: "Europe/Berlin".to_owned(),
        };
        let outcome = timezone_in(&berlin, false, root.path()).unwrap();
        assert_eq!(
            outcome.changes,
            [
                "set the timezone to `Europe/Berlin` (was UTC)",
                "write `Europe/Berlin` to /etc/timezone"
            ]
        );
        assert_eq!(
            std::fs::read_link(root.path().join("etc/localtime")).unwrap(),
            std::path::Path::new("/usr/share/zoneinfo/Europe/Berlin")
        );
        assert!(!timezone_in(&berlin, false, root.path()).unwrap().changed);
        let mars = TimezoneArgs {
            name: "Mars/Olympus".to_owned(),
        };
        assert!(
            timezone_in(&mars, false, root.path())
                .unwrap_err()
                .starts_with("unknown timezone `Mars/Olympus`")
        );
    }
}
