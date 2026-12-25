use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ember_module::{
    Effect, Error, Outcome, Package, Problem, Result, Text, Value, from_value, read, write,
};
use serde::Deserialize;
use sha1::{Digest, Sha1};

const BLOCK: usize = 64;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum State {
    Present,
    Absent,
}

#[derive(Deserialize)]
struct Args {
    name: String,
    key: Option<String>,
    path: String,
    hash_host: bool,
    state: State,
}

fn key_type(word: &str) -> bool {
    word.starts_with("ssh-") || word.starts_with("ecdsa-") || word.starts_with("sk-")
}

fn parse_key(key: &str) -> Option<(Option<&str>, &str, &str)> {
    let words: Vec<&str> = key.split_whitespace().collect();
    match words.as_slice() {
        [kind, blob, ..] if key_type(kind) => Some((None, kind, blob)),
        [hosts, kind, blob, ..] if key_type(kind) => Some((Some(hosts), kind, blob)),
        _ => None,
    }
}

fn hmac(salt: &[u8], message: &[u8]) -> Vec<u8> {
    let mut key = [0u8; BLOCK];
    for (slot, byte) in key.iter_mut().zip(salt) {
        *slot = *byte;
    }
    let pad = |with: u8| key.iter().map(|byte| byte ^ with).collect::<Vec<u8>>();
    let inner = Sha1::new()
        .chain_update(pad(0x36))
        .chain_update(message)
        .finalize();
    Sha1::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize()
        .to_vec()
}

fn matches_host(hosts: &str, name: &str) -> bool {
    hosts.split(',').any(|host| {
        match host
            .strip_prefix("|1|")
            .and_then(|rest| rest.split_once('|'))
        {
            Some((salt, hash)) => match (STANDARD.decode(salt), STANDARD.decode(hash)) {
                (Ok(salt), Ok(hash)) => hmac(&salt, name.as_bytes()) == hash,
                _ => false,
            },
            None => host == name,
        }
    })
}

fn hashed(name: &str) -> Result<String> {
    let mut salt = [0u8; 20];
    getrandom::fill(&mut salt)
        .map_err(|error| Error::failed(format!("cannot draw a random salt: {error}")))?;
    Ok(format!(
        "|1|{}|{}",
        STANDARD.encode(salt),
        STANDARD.encode(hmac(&salt, name.as_bytes()))
    ))
}

struct Entry<'a> {
    hosts: &'a str,
    kind: &'a str,
    blob: &'a str,
}

fn entry(line: &str) -> Option<Entry<'_>> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('@') {
        return None;
    }
    let mut words = trimmed.split_whitespace();
    Some(Entry {
        hosts: words.next()?,
        kind: words.next()?,
        blob: words.next()?,
    })
}

fn ours<'a>(line: &'a str, name: &str) -> Option<Entry<'a>> {
    entry(line).filter(|found| matches_host(found.hosts, name))
}

enum Edit {
    Added,
    Replaced,
    Removed,
}

fn edit(
    content: &str,
    name: &str,
    key: Option<(&str, &str)>,
    line: &str,
) -> Option<(Vec<String>, Edit)> {
    let mut lines: Vec<String> = content.lines().map(str::to_owned).collect();
    let Some((kind, blob)) = key else {
        let before = lines.len();
        lines.retain(|line| ours(line, name).is_none());
        return (lines.len() < before).then_some((lines, Edit::Removed));
    };
    if lines
        .iter()
        .any(|line| ours(line, name).is_some_and(|found| found.kind == kind && found.blob == blob))
    {
        return None;
    }
    let before = lines.len();
    lines.retain(|line| ours(line, name).is_none_or(|found| found.kind != kind));
    let replaced = lines.len() < before;
    lines.push(line.to_owned());
    Some((
        lines,
        if replaced {
            Edit::Replaced
        } else {
            Edit::Added
        },
    ))
}

struct Ssh;

impl Package for Ssh {
    fn validate(_module: &str, args: &Value) -> Vec<Problem> {
        let mut problems = Vec::new();
        let name = args.get("name").and_then(Value::as_str).unwrap_or_default();
        if name.is_empty() || name.contains(|c: char| c.is_whitespace() || c == ',') {
            problems.push(Problem::new(
                "name",
                "`name` must be one host, such as `github.com` or `[git.example.org]:2222`",
            ));
        }
        let key = args.get("key").and_then(Value::as_str);
        let present = args.get("state").and_then(Value::as_str) != Some("absent");
        match key.map(|key| (key, parse_key(key))) {
            None if present => problems.push(Problem::new("key", "`ssh.known_host` needs `key`")),
            Some((_, None)) => problems.push(
                Problem::new(
                    "key",
                    "`key` must be a public key line such as `ssh-ed25519 AAAA…`",
                )
                .hint("`ssh-keyscan <host>` prints the lines for a host"),
            ),
            Some((_, Some((Some(hosts), _, _)))) if !hosts.split(',').any(|host| host == name) => {
                problems.push(Problem::new(
                    "key",
                    format!("the key is for `{hosts}`, not for `{name}`"),
                ));
            }
            _ => {}
        }
        problems
    }

    fn run(module: &str, args: &Value, check: bool) -> Result<Outcome> {
        if module != "known_host" {
            return Err(Error::failed(format!(
                "the ssh package has no module `{module}`"
            )));
        }
        let args: Args = from_value(args)?;
        let key = match (args.state, args.key.as_deref().and_then(parse_key)) {
            (State::Present, Some((_, kind, blob))) => Some((kind, blob)),
            (State::Present, None) => return Err(Error::failed("`key` is not a public key line")),
            (State::Absent, _) => None,
        };
        let content = read(&args.path)?
            .map(|content| String::from_utf8_lossy(&content).into_owned())
            .unwrap_or_default();
        let host = if args.hash_host {
            hashed(&args.name)?
        } else {
            args.name.clone()
        };
        let line = key.map_or(String::new(), |(kind, blob)| {
            format!("{host} {kind} {blob}")
        });
        let Some((lines, done)) = edit(&content, &args.name, key, &line) else {
            return Ok(Outcome::unchanged());
        };
        if !check {
            let mut text = lines.join("\n");
            text.push('\n');
            write(&args.path, text.as_bytes(), Some(0o644))?;
        }
        let shown = |text: Text| {
            text.plain(" for ")
                .name(&args.name)
                .plain(" in ")
                .path(&args.path)
        };
        Ok(match done {
            Edit::Added => {
                Outcome::unchanged().change(Effect::Add, "add", shown(Text::new().plain("the key")))
            }
            Edit::Replaced => Outcome::unchanged().change(
                Effect::Update,
                "replace",
                shown(Text::new().plain("the key")),
            ),
            Edit::Removed => Outcome::unchanged().change(
                Effect::Remove,
                "remove",
                shown(Text::new().plain("the keys")),
            ),
        })
    }
}

ember_module::package!(Ssh);

#[cfg(test)]
mod tests {
    use super::{Edit, edit, hmac, matches_host, parse_key};
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;

    const ED: (&str, &str) = (
        "ssh-ed25519",
        "AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl",
    );

    #[test]
    fn hashed_hosts_are_recognised() {
        let salt = b"0123456789abcdefghij";
        let hosts = format!(
            "|1|{}|{}",
            STANDARD.encode(salt),
            STANDARD.encode(hmac(salt, b"github.com"))
        );
        assert!(matches_host(&hosts, "github.com"));
        assert!(!matches_host(&hosts, "gitlab.com"));
        assert!(matches_host("gitlab.com,github.com", "github.com"));
    }

    #[test]
    fn hmac_matches_the_published_vectors() {
        let digest = hmac(b"key", b"The quick brown fox jumps over the lazy dog");
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(hex, "de7c9b85b8b78aa6bc8a7a36f70a90701c9db4d9");
    }

    #[test]
    fn keys_are_added_replaced_and_removed() {
        let file = "# managed\nother.example ssh-rsa AAAAB3\n";
        let line = format!("github.com {} {}", ED.0, ED.1);
        let (added, done) = edit(file, "github.com", Some(ED), &line).unwrap();
        assert!(matches!(done, Edit::Added));
        assert_eq!(added.last(), Some(&line));
        let joined = added.join("\n");
        assert!(edit(&joined, "github.com", Some(ED), &line).is_none());
        let newer = ("ssh-ed25519", "AAAAnew");
        let (replaced, done) = edit(
            &joined,
            "github.com",
            Some(newer),
            "github.com ssh-ed25519 AAAAnew",
        )
        .unwrap();
        assert!(matches!(done, Edit::Replaced));
        assert_eq!(replaced.len(), 3);
        let (removed, done) = edit(&joined, "github.com", None, "").unwrap();
        assert!(matches!(done, Edit::Removed));
        assert_eq!(removed, ["# managed", "other.example ssh-rsa AAAAB3"]);
        assert!(edit(file, "github.com", None, "").is_none());
    }

    #[test]
    fn key_lines_with_or_without_a_host_are_read() {
        assert_eq!(
            parse_key("ssh-ed25519 AAAA comment"),
            Some((None, "ssh-ed25519", "AAAA"))
        );
        assert_eq!(
            parse_key("github.com ecdsa-sha2-nistp256 AAAA"),
            Some((Some("github.com"), "ecdsa-sha2-nistp256", "AAAA"))
        );
        assert_eq!(parse_key("hello"), None);
    }
}
