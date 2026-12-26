use ember_module::{Error, Outcome, Package, Problem, Result, Value, read, run, stat};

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
const APK_INSTALLED: &str = "/lib/apk/db/installed";
const RPM: &str = "/usr/bin/rpm";
const PACMAN: &str = "/usr/bin/pacman";
const RPM_QUERY: [&str; 4] = [
    "rpm",
    "-qa",
    "--qf",
    "%{NAME} %{VERSION}-%{RELEASE} %{ARCH}\n",
];
const PACMAN_QUERY: [&str; 4] = ["env", "LC_ALL=C", "pacman", "-Qi"];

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

fn add(found: &mut Vec<(String, Value)>, name: &str, version: &str, arch: &str) {
    if !found.iter().any(|(known, _)| known == name) {
        found.push((
            name.to_owned(),
            Value::map([("version", version), ("arch", arch)]),
        ));
    }
}

fn stanzas<'a>(
    text: &'a str,
    separator: &'a str,
) -> impl Iterator<Item = impl Fn(&str) -> Option<&'a str>> {
    text.split("\n\n").map(move |stanza| {
        move |name: &str| {
            stanza.lines().find_map(|line| {
                let (key, value) = line.split_once(separator)?;
                (key.trim_end() == name).then(|| value.trim())
            })
        }
    })
}

fn dpkg(status: &str) -> Vec<(String, Value)> {
    let mut found = Vec::new();
    for field in stanzas(status, ":") {
        if let (Some(name), Some(state), Some(version), Some(arch)) = (
            field("Package"),
            field("Status"),
            field("Version"),
            field("Architecture"),
        ) && state.ends_with(" installed")
        {
            add(&mut found, name, version, arch);
        }
    }
    found
}

fn apk(installed: &str) -> Vec<(String, Value)> {
    let mut found = Vec::new();
    for field in stanzas(installed, ":") {
        if let (Some(name), Some(version), Some(arch)) = (field("P"), field("V"), field("A")) {
            add(&mut found, name, version, arch);
        }
    }
    found
}

fn pacman(info: &str) -> Vec<(String, Value)> {
    let mut found = Vec::new();
    for field in stanzas(info, " : ") {
        if let (Some(name), Some(version), Some(arch)) =
            (field("Name"), field("Version"), field("Architecture"))
        {
            add(&mut found, name, version, arch);
        }
    }
    found
}

fn rpm(listed: &str) -> Vec<(String, Value)> {
    let mut found = Vec::new();
    for line in listed.lines() {
        if let [name, version, arch] = line.split_whitespace().collect::<Vec<_>>().as_slice() {
            add(&mut found, name, version, arch);
        }
    }
    found
}

fn packages() -> Result<Vec<(String, Value)>> {
    if let Some(status) = read(DPKG_STATUS)? {
        return Ok(dpkg(&String::from_utf8_lossy(&status)));
    }
    if let Some(installed) = read(APK_INSTALLED)? {
        return Ok(apk(&String::from_utf8_lossy(&installed)));
    }
    if stat(RPM)?.is_some() {
        return Ok(rpm(&output(&RPM_QUERY)?));
    }
    if stat(PACMAN)?.is_some() {
        return Ok(pacman(&output(&PACMAN_QUERY)?));
    }
    Err(Error::failed(
        "the host has none of dpkg, apk, rpm and pacman, which `facts.packages` reads",
    ))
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
            "packages" => Ok(Outcome::unchanged().with("packages", Value::Map(packages()?))),
            other => Err(Error::failed(format!(
                "the facts package has no module `{other}`"
            ))),
        }
    }
}

ember_module::package!(Facts);

#[cfg(test)]
mod tests {
    use super::{Service, Value, apk, dpkg, pacman, rpm, services};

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
        let found = dpkg(status);
        let names: Vec<&str> = found.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["nginx", "libc6"]);
        assert_eq!(
            found.get(1).map(|(_, fields)| fields.clone()),
            Some(Value::map([("version", "2.36-9"), ("arch", "amd64")]))
        );
    }

    #[test]
    fn apk_rpm_and_pacman_databases_are_read() {
        let entry = |version: &str, arch: &str| Value::map([("version", version), ("arch", arch)]);
        let pair = |name: &str, version: &str, arch: &str| (name.to_owned(), entry(version, arch));
        assert_eq!(
            apk(
                "C:Q1VF=\nP:busybox\nV:1.37.0-r30\nA:x86_64\nT:Size optimized toolbox\n\nP:musl\nV:1.2.5-r10\nA:x86_64\n"
            ),
            [
                pair("busybox", "1.37.0-r30", "x86_64"),
                pair("musl", "1.2.5-r10", "x86_64")
            ]
        );
        assert_eq!(
            rpm(
                "bash 5.3.15-2.fc45 x86_64\nkernel-core 6.17.1-300.fc45 x86_64\nkernel-core 6.16.9-300.fc45 x86_64\n"
            ),
            [
                pair("bash", "5.3.15-2.fc45", "x86_64"),
                pair("kernel-core", "6.17.1-300.fc45", "x86_64")
            ]
        );
        assert_eq!(
            pacman(
                "Name            : acl\nVersion         : 2.4.0-1\nDescription     : Access control list utilities : and more\nArchitecture    : x86_64\n\nName            : tzdata\nVersion         : 2025b-1\nArchitecture    : any\n"
            ),
            [
                pair("acl", "2.4.0-1", "x86_64"),
                pair("tzdata", "2025b-1", "any")
            ]
        );
    }
}
