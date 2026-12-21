use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use ember_model::Shape;
use ember_protocol::Data;

pub fn shape() -> Shape {
    let text = || Shape::Unknown;
    Shape::map([
        (
            "os",
            Shape::map([
                ("id", text()),
                ("name", text()),
                ("family", text()),
                ("version", text()),
                ("major", text()),
                ("codename", text()),
                ("kernel", text()),
            ]),
        ),
        ("architecture", text()),
        ("hostname", text()),
        ("cpu", Shape::map([("count", text())])),
        ("memory", Shape::map([("total_mb", text())])),
        ("service_manager", text()),
        (
            "user",
            Shape::map([
                ("name", text()),
                ("uid", text()),
                ("gid", text()),
                ("home", text()),
            ]),
        ),
    ])
}

pub fn gather() -> Data {
    gather_from(Path::new("/"))
}

fn gather_from(root: &Path) -> Data {
    let read = |path: &str| fs::read_to_string(root.join(path)).unwrap_or_default();
    let release = os_release(&read("etc/os-release"));
    let field = |key: &str| {
        release
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
    };
    let id = field("ID").unwrap_or_else(|| "linux".to_owned());
    let like = field("ID_LIKE").unwrap_or_default();
    let version = field("VERSION_ID").unwrap_or_default();
    let major = version
        .split('.')
        .next()
        .and_then(|part| part.parse::<i64>().ok())
        .map_or(Data::Null, Data::Int);
    let codename = field("VERSION_CODENAME")
        .or_else(|| field("UBUNTU_CODENAME"))
        .filter(|name| !name.is_empty())
        .map_or(Data::Null, Data::Str);
    let processors = read("proc/cpuinfo")
        .lines()
        .filter(|line| line.starts_with("processor"))
        .count();
    let count = if processors > 0 {
        processors
    } else {
        std::thread::available_parallelism().map_or(1, usize::from)
    };
    let total_kb = read("proc/meminfo")
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|number| number.parse::<i64>().ok())
        .unwrap_or(0);
    let manager = if root.join("run/systemd/system").is_dir() {
        "systemd".to_owned()
    } else {
        read("proc/1/comm").trim().to_owned()
    };
    let (uid, gid) = fs::metadata("/proc/self").map_or((0, 0), |meta| (meta.uid(), meta.gid()));
    let passwd = read("etc/passwd");
    let account = passwd.lines().find_map(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        match fields.as_slice() {
            [name, _, id, _, _, home, ..] if id.parse::<u32>().ok() == Some(uid) => {
                Some(((*name).to_owned(), (*home).to_owned()))
            }
            _ => None,
        }
    });
    let (user, home) =
        account.unwrap_or_else(|| (uid.to_string(), std::env::var("HOME").unwrap_or_default()));
    let text = |value: &str| Data::Str(value.to_owned());
    let map = |fields: Vec<(&str, Data)>| {
        Data::Map(
            fields
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    };
    map(vec![
        (
            "os",
            map(vec![
                ("id", text(&id)),
                ("name", text(&field("NAME").unwrap_or_else(|| id.clone()))),
                ("family", text(&family(&id, &like))),
                ("version", text(&version)),
                ("major", major),
                ("codename", codename),
                ("kernel", text(read("proc/sys/kernel/osrelease").trim())),
            ]),
        ),
        ("architecture", text(std::env::consts::ARCH)),
        ("hostname", text(read("proc/sys/kernel/hostname").trim())),
        (
            "cpu",
            map(vec![(
                "count",
                Data::Int(i64::try_from(count).unwrap_or(i64::MAX)),
            )]),
        ),
        (
            "memory",
            map(vec![("total_mb", Data::Int(total_kb / 1024))]),
        ),
        ("service_manager", text(&manager)),
        (
            "user",
            map(vec![
                ("name", text(&user)),
                ("uid", Data::Int(i64::from(uid))),
                ("gid", Data::Int(i64::from(gid))),
                ("home", text(&home)),
            ]),
        ),
    ])
}

fn os_release(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.trim().split_once('=')?;
            if key.starts_with('#') {
                return None;
            }
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|rest| rest.strip_suffix('"'))
                .or_else(|| {
                    value
                        .strip_prefix('\'')
                        .and_then(|rest| rest.strip_suffix('\''))
                })
                .unwrap_or(value);
            Some((key.to_owned(), value.replace("\\\"", "\"")))
        })
        .collect()
}

fn family(id: &str, like: &str) -> String {
    let names: Vec<&str> = std::iter::once(id).chain(like.split_whitespace()).collect();
    let has = |wanted: &[&str]| names.iter().any(|name| wanted.contains(name));
    if has(&["debian", "ubuntu"]) {
        "debian"
    } else if has(&["rhel", "fedora", "centos"]) {
        "redhat"
    } else if has(&["suse", "opensuse"]) {
        "suse"
    } else if has(&["arch"]) {
        "arch"
    } else if has(&["alpine"]) {
        "alpine"
    } else {
        id
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use ember_protocol::Data;

    use super::{gather_from, shape};

    fn get<'a>(data: &'a Data, path: &str) -> &'a Data {
        path.split('.').fold(data, |data, key| match data {
            Data::Map(fields) => fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value)
                .unwrap_or_else(|| panic!("no {key}")),
            _ => panic!("{key} is not in a map"),
        })
    }

    #[test]
    fn facts_come_from_the_system_files() {
        let root = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = root.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "etc/os-release",
            "PRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\nNAME=\"Ubuntu\"\nVERSION_ID=\"24.04\"\nID=ubuntu\nID_LIKE=debian\nUBUNTU_CODENAME=noble\n",
        );
        write(
            "proc/cpuinfo",
            "processor\t: 0\nflags: x\n\nprocessor\t: 1\n",
        );
        write(
            "proc/meminfo",
            "MemTotal:        4030464 kB\nMemFree: 1 kB\n",
        );
        write("proc/sys/kernel/osrelease", "6.8.0-45-generic\n");
        write("proc/sys/kernel/hostname", "web1\n");
        std::fs::create_dir_all(root.path().join("run/systemd/system")).unwrap();
        let facts = gather_from(root.path());
        let text = |value: &str| Data::Str(value.to_owned());
        assert_eq!(get(&facts, "os.id"), &text("ubuntu"));
        assert_eq!(get(&facts, "os.name"), &text("Ubuntu"));
        assert_eq!(get(&facts, "os.family"), &text("debian"));
        assert_eq!(get(&facts, "os.version"), &text("24.04"));
        assert_eq!(get(&facts, "os.major"), &Data::Int(24));
        assert_eq!(get(&facts, "os.codename"), &text("noble"));
        assert_eq!(get(&facts, "os.kernel"), &text("6.8.0-45-generic"));
        assert_eq!(get(&facts, "hostname"), &text("web1"));
        assert_eq!(get(&facts, "cpu.count"), &Data::Int(2));
        assert_eq!(get(&facts, "memory.total_mb"), &Data::Int(3936));
        assert_eq!(get(&facts, "service_manager"), &text("systemd"));
        let ember_model::Shape::Map(fields) = shape() else {
            panic!("facts are a map");
        };
        let Data::Map(gathered) = &facts else {
            panic!("facts are a map");
        };
        let names: Vec<&str> = gathered.iter().map(|(name, _)| name.as_str()).collect();
        let planned: Vec<&str> = fields.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, planned);
    }

    #[test]
    fn a_bare_system_still_has_every_fact() {
        let root = tempfile::tempdir().unwrap();
        let facts = gather_from(root.path());
        assert_eq!(get(&facts, "os.id"), &Data::Str("linux".to_owned()));
        assert_eq!(get(&facts, "os.major"), &Data::Null);
        assert_eq!(get(&facts, "os.codename"), &Data::Null);
    }
}
