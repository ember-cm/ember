use std::fs;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

use ember_model::{Error, Node, Value};
use ember_protocol::{Change, Data};
use serde::{Deserialize, Serialize};

use crate::args::fields;
use crate::{Outcome, map};

pub const NAME: &str = "reboot";
pub const ARGUMENTS: &[&str] = &["pre_reboot_delay", "post_reboot_delay", "reboot_timeout"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RebootArgs {
    pub pre_reboot_delay: u64,
    pub post_reboot_delay: u64,
    pub reboot_timeout: u64,
}

pub fn from_node(node: &Node) -> Result<RebootArgs, Error> {
    let entries = fields(NAME, node, ARGUMENTS)?;
    let seconds = |key: &str, default: u64| match entries.get(key) {
        None => Ok(default),
        Some(found) => match found.value {
            Value::Int(number) => u64::try_from(number).map_err(|_| ()),
            _ => Err(()),
        }
        .map_err(|()| {
            Error::new(
                found.origin.clone(),
                format!("`{key}` must be a number of seconds"),
            )
        }),
    };
    Ok(RebootArgs {
        pre_reboot_delay: seconds("pre_reboot_delay", 0)?,
        post_reboot_delay: seconds("post_reboot_delay", 0)?,
        reboot_timeout: seconds("reboot_timeout", 600)?.max(1),
    })
}

pub fn run(args: &RebootArgs, check: bool) -> Result<Outcome, String> {
    let boot = boot()?;
    if !check {
        let root = fs::metadata("/proc/self")
            .map(|meta| meta.uid() == 0)
            .unwrap_or(false);
        if !root {
            return Err("rebooting needs root (run the task with `become: true`)".to_owned());
        }
        let script = format!(
            "sleep {}; shutdown -r now || systemctl reboot || reboot",
            args.pre_reboot_delay.max(1)
        );
        Command::new("/bin/sh")
            .args(["-c", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(|error| format!("cannot start the reboot: {error}"))?;
    }
    Ok(Outcome {
        changed: true,
        failed: false,
        skipped: None,
        changes: vec![Change::update("reboot", "the host")],
        data: map(vec![("boot", Data::Str(boot))]),
    })
}

fn boot() -> Result<String, String> {
    let id = fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .map_err(|error| format!("cannot read the boot id: {error}"))?;
    let init = fs::read_to_string("/proc/1/stat")
        .map_err(|error| format!("cannot read when the system started: {error}"))?;
    let started = init
        .rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().nth(19))
        .ok_or("cannot read when the system started")?;
    Ok(format!("{} {started}", id.trim()))
}

#[cfg(test)]
mod tests {
    use super::{RebootArgs, from_node};

    fn parse(yaml: &str) -> Result<RebootArgs, String> {
        from_node(&ember_yaml::load(yaml, "t.yml").unwrap()).map_err(|error| error.to_string())
    }

    #[test]
    fn waits_ten_minutes_unless_told_otherwise() {
        assert_eq!(
            parse("{}"),
            Ok(RebootArgs {
                pre_reboot_delay: 0,
                post_reboot_delay: 0,
                reboot_timeout: 600,
            })
        );
        assert_eq!(
            parse("{reboot_timeout: 90, post_reboot_delay: 5}")
                .map(|args| (args.reboot_timeout, args.post_reboot_delay)),
            Ok((90, 5))
        );
        let error = parse("{reboot_timeout: soon}").unwrap_err();
        assert!(
            error.contains("`reboot_timeout` must be a number of seconds"),
            "{error}"
        );
        let error = parse("{msg: bye}").unwrap_err();
        assert!(error.contains("msg"), "{error}");
    }
}
