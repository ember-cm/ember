use ember_module::{Error, Outcome, Package, Problem, Result, Value, read, run};

const LIST_UNITS: [&str; 7] = [
    "systemctl",
    "list-units",
    "--type=service",
    "--all",
    "--plain",
    "--no-legend",
    "--no-pager",
];
const LIST_FILES: [&str; 6] = [
    "systemctl",
    "list-unit-files",
    "--type=service",
    "--plain",
    "--no-legend",
    "--no-pager",
];
const DPKG_STATUS: &str = "/var/lib/dpkg/status";

#[derive(Debug, PartialEq, Eq)]
struct Service {
    name: String,
    active: String,
    state: String,
    enabled: String,
}

fn output(argv: &[&str]) -> Result<String> {
    let ran = run(argv, None)?;
    if ran.code != 0 {
        return Err(Error::failed(format!(
            "`{}` failed with exit code {}: {}",
            argv.first().copied().unwrap_or_default(),
            ran.code,
            String::from_utf8_lossy(&ran.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&ran.stdout).into_owned())
}

fn services(units: &str, files: &str) -> Vec<Service> {
    let mut found: Vec<Service> = Vec::new();
    for line in units.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let [name, _load, active, state, ..] = words.as_slice() else {
            continue;
        };
        found.push(Service {
            name: (*name).to_owned(),
            active: (*active).to_owned(),
            state: (*state).to_owned(),
            enabled: "unknown".to_owned(),
        });
    }
    for line in files.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let [name, enabled, ..] = words.as_slice() else {
            continue;
        };
        if name.contains("@.") {
            continue;
        }
        match found.iter_mut().find(|service| service.name == *name) {
            Some(service) => (*enabled).clone_into(&mut service.enabled),
            None => found.push(Service {
                name: (*name).to_owned(),
                active: "inactive".to_owned(),
                state: "dead".to_owned(),
                enabled: (*enabled).to_owned(),
            }),
        }
    }
    found
}

fn packages(status: &str) -> Vec<(String, Value)> {
    let mut found: Vec<(String, Value)> = Vec::new();
    for stanza in status.split("\n\n") {
        let field = |name: &str| {
            stanza.lines().find_map(|line| {
                line.strip_prefix(name)
                    .and_then(|rest| rest.strip_prefix(':'))
                    .map(str::trim)
            })
        };
        let (Some(name), Some(state), Some(version), Some(arch)) = (
            field("Package"),
            field("Status"),
            field("Version"),
            field("Architecture"),
        ) else {
            continue;
        };
        if !state.ends_with(" installed") || found.iter().any(|(known, _)| known == name) {
            continue;
        }
        found.push((
            name.to_owned(),
            Value::map([("version", version), ("arch", arch)]),
        ));
    }
    found
}

struct Facts;

impl Package for Facts {
    fn validate(_module: &str, _args: &Value) -> Vec<Problem> {
        Vec::new()
    }

    fn run(module: &str, _args: &Value, _check: bool) -> Result<Outcome> {
        match module {
            "services" => {
                let found = services(&output(&LIST_UNITS)?, &output(&LIST_FILES)?);
                let map = found.into_iter().map(|service| {
                    let fields = Value::map([
                        ("active", service.active),
                        ("state", service.state),
                        ("enabled", service.enabled),
                    ]);
                    (service.name, fields)
                });
                Ok(Outcome::unchanged().with("services", Value::map(map)))
            }
            "packages" => {
                let Some(status) = read(DPKG_STATUS)? else {
                    return Err(Error::failed(format!(
                        "`{DPKG_STATUS}` does not exist; `facts.packages` lists dpkg packages only"
                    )));
                };
                let found = packages(&String::from_utf8_lossy(&status));
                Ok(Outcome::unchanged().with("packages", Value::Map(found)))
            }
            other => Err(Error::failed(format!(
                "the facts package has no module `{other}`"
            ))),
        }
    }
}

ember_module::package!(Facts);

#[cfg(test)]
mod tests {
    use super::{Service, Value, packages, services};

    #[test]
    fn services_join_units_and_unit_files() {
        let units = "ssh.service loaded active running OpenBSD Secure Shell server\ncron.service loaded failed failed Regular background program\n";
        let files = "ssh.service enabled enabled\nnginx.service disabled enabled\ngetty@.service enabled enabled\n";
        assert_eq!(
            services(units, files),
            [
                Service {
                    name: "ssh.service".to_owned(),
                    active: "active".to_owned(),
                    state: "running".to_owned(),
                    enabled: "enabled".to_owned(),
                },
                Service {
                    name: "cron.service".to_owned(),
                    active: "failed".to_owned(),
                    state: "failed".to_owned(),
                    enabled: "unknown".to_owned(),
                },
                Service {
                    name: "nginx.service".to_owned(),
                    active: "inactive".to_owned(),
                    state: "dead".to_owned(),
                    enabled: "disabled".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn packages_keep_installed_ones_once() {
        let status = "Package: nginx\nStatus: install ok installed\nArchitecture: amd64\nVersion: 1.22.1-9\n\nPackage: libc6\nStatus: install ok installed\nArchitecture: amd64\nVersion: 2.36-9\n\nPackage: libc6\nStatus: install ok installed\nArchitecture: i386\nVersion: 2.36-9\n\nPackage: old\nStatus: deinstall ok config-files\nArchitecture: all\nVersion: 1.0\n";
        let found = packages(status);
        let names: Vec<&str> = found.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["nginx", "libc6"]);
        assert_eq!(
            found.get(1).map(|(_, fields)| fields.clone()),
            Some(Value::map([("version", "2.36-9"), ("arch", "amd64")]))
        );
    }
}
