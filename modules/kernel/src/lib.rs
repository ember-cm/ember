use ember_module::{
    Effect, Error, Outcome, Package, Problem, Result, Text, Value, from_value, read, remove, run,
    stat, write,
};
use serde::Deserialize;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum State {
    Present,
    Absent,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Persistent {
    Present,
    Absent,
    Disabled,
}

#[derive(Deserialize)]
struct Args {
    name: String,
    state: State,
    params: Option<String>,
    persistent: Persistent,
}

fn kernel_name(name: &str) -> String {
    name.replace('-', "_")
}

fn listed(modules: &str, name: &str) -> bool {
    let wanted = kernel_name(name);
    modules
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .any(|found| found == wanted)
}

fn loaded(name: &str) -> Result<bool> {
    let modules = read("/proc/modules")?
        .map(|content| String::from_utf8_lossy(&content).into_owned())
        .unwrap_or_default();
    if listed(&modules, name) {
        return Ok(true);
    }
    Ok(stat(&format!("/sys/module/{}", kernel_name(name)))?.is_some())
}

fn modprobe(argv: &[&str]) -> Result<()> {
    let ran = run(argv, None)?;
    if ran.code == 0 {
        return Ok(());
    }
    Err(Error::failed(format!(
        "`{}` failed with exit code {}: {}",
        argv.join(" "),
        ran.code,
        String::from_utf8_lossy(&ran.stderr).trim()
    )))
}

fn wanted_files(args: &Args) -> Vec<(String, Option<String>)> {
    let load = format!("/etc/modules-load.d/{}.conf", args.name);
    let options = format!("/etc/modprobe.d/{}.conf", args.name);
    match args.persistent {
        Persistent::Disabled => Vec::new(),
        Persistent::Absent => vec![(load, None), (options, None)],
        Persistent::Present => {
            let params = args
                .params
                .as_deref()
                .map(str::trim)
                .filter(|params| !params.is_empty());
            vec![
                (load, Some(format!("{}\n", args.name))),
                (
                    options,
                    params.map(|params| format!("options {} {params}\n", args.name)),
                ),
            ]
        }
    }
}

struct Kernel;

impl Package for Kernel {
    fn validate(_module: &str, args: &Value) -> Vec<Problem> {
        let mut problems = Vec::new();
        let name = args.get("name").and_then(Value::as_str).unwrap_or_default();
        let valid = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !valid {
            problems.push(Problem::new(
                "name",
                "`name` must be a kernel module name such as `br_netfilter`",
            ));
        }
        if args
            .get("params")
            .and_then(Value::as_str)
            .is_some_and(|params| params.contains('\n'))
        {
            problems.push(Problem::new("params", "`params` must be one line"));
        }
        let absent = args.get("state").and_then(Value::as_str) == Some("absent");
        if absent && args.get("persistent").and_then(Value::as_str) == Some("present") {
            problems.push(Problem::new(
                "persistent",
                "a module that is removed cannot be loaded at boot",
            ));
        }
        problems
    }

    fn run(module: &str, args: &Value, check: bool) -> Result<Outcome> {
        if module != "module" {
            return Err(Error::failed(format!(
                "the kernel package has no module `{module}`"
            )));
        }
        let args: Args = from_value(args)?;
        let mut outcome = Outcome::unchanged();
        for (path, content) in wanted_files(&args) {
            let current = read(&path)?;
            match content {
                Some(content) if current.as_deref() != Some(content.as_bytes()) => {
                    let (effect, verb) = if current.is_some() {
                        (Effect::Update, "update")
                    } else {
                        (Effect::Add, "create")
                    };
                    if !check {
                        write(&path, content.as_bytes(), Some(0o644))?;
                    }
                    outcome = outcome.change(effect, verb, Text::new().path(&path));
                }
                None if current.is_some() => {
                    if !check {
                        remove(&path)?;
                    }
                    outcome = outcome.change(Effect::Remove, "remove", Text::new().path(&path));
                }
                _ => {}
            }
        }
        let was_loaded = loaded(&args.name)?;
        let shown = Text::new().plain("the kernel module ").name(&args.name);
        let now_loaded = match (args.state, was_loaded) {
            (State::Present, false) => {
                if !check {
                    let mut argv = vec!["modprobe", args.name.as_str()];
                    argv.extend(
                        args.params
                            .as_deref()
                            .unwrap_or_default()
                            .split_whitespace(),
                    );
                    modprobe(&argv)?;
                }
                outcome = outcome.change(Effect::Add, "load", shown);
                true
            }
            (State::Absent, true) => {
                if !check {
                    modprobe(&["modprobe", "-r", args.name.as_str()])?;
                }
                outcome = outcome.change(Effect::Remove, "unload", shown);
                false
            }
            (_, loaded) => loaded,
        };
        Ok(outcome.with("loaded", now_loaded))
    }
}

ember_module::package!(Kernel);

#[cfg(test)]
mod tests {
    use super::{Args, Persistent, State, listed, wanted_files};

    #[test]
    fn modules_are_found_with_either_spelling() {
        let modules = "br_netfilter 32768 0 - Live 0x0\noverlay 151552 4 - Live 0x0\n";
        assert!(listed(modules, "br_netfilter"));
        assert!(listed(modules, "br-netfilter"));
        assert!(!listed(modules, "br"));
    }

    #[test]
    fn persistent_modules_get_their_files() {
        let args = Args {
            name: "nf_conntrack".to_owned(),
            state: State::Present,
            params: Some("hashsize=4096".to_owned()),
            persistent: Persistent::Present,
        };
        assert_eq!(
            wanted_files(&args),
            [
                (
                    "/etc/modules-load.d/nf_conntrack.conf".to_owned(),
                    Some("nf_conntrack\n".to_owned())
                ),
                (
                    "/etc/modprobe.d/nf_conntrack.conf".to_owned(),
                    Some("options nf_conntrack hashsize=4096\n".to_owned())
                ),
            ]
        );
        let plain = Args {
            params: None,
            ..args
        };
        assert_eq!(
            wanted_files(&plain)
                .get(1)
                .and_then(|(_, content)| content.clone()),
            None
        );
        let off = Args {
            persistent: Persistent::Disabled,
            ..plain
        };
        assert!(wanted_files(&off).is_empty());
    }
}
