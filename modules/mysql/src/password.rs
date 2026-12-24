use sha1::Sha1;
use sha2::{Digest, Sha256};

const CRYPT: &[u8; 64] = b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const SHA2_PREFIX: &[u8] = b"$A$";
const SHA2_SALT: usize = 20;

pub enum Matches {
    Yes,
    No,
    Unknown,
}

pub fn matches(plugin: &str, stored: &[u8], password: &str) -> Matches {
    let same = |yes: bool| if yes { Matches::Yes } else { Matches::No };
    match plugin {
        "mysql_native_password" => same(stored == native(password).as_bytes()),
        "caching_sha2_password" => match caching_sha2(stored, password) {
            Some(yes) => same(yes),
            None => Matches::Unknown,
        },
        _ => Matches::Unknown,
    }
}

fn native(password: &str) -> String {
    let twice = Sha1::digest(Sha1::digest(password.as_bytes()));
    let hex: String = twice.iter().map(|byte| format!("{byte:02X}")).collect();
    format!("*{hex}")
}

fn caching_sha2(stored: &[u8], password: &str) -> Option<bool> {
    let rest = stored.strip_prefix(SHA2_PREFIX)?;
    let rounds: usize = std::str::from_utf8(rest.get(..3)?).ok()?.parse().ok()?;
    let rest = rest.get(3..)?.strip_prefix(b"$")?;
    let salt = rest.get(..SHA2_SALT)?;
    let hash = rest.get(SHA2_SALT..)?;
    Some(sha256_crypt(password.as_bytes(), salt, rounds.checked_mul(1000)?) == hash)
}

fn repeated(digest: &[u8], length: usize) -> Vec<u8> {
    digest.iter().copied().cycle().take(length).collect()
}

fn sha256_crypt(password: &[u8], salt: &[u8], rounds: usize) -> Vec<u8> {
    let alternate = Sha256::new()
        .chain_update(password)
        .chain_update(salt)
        .chain_update(password)
        .finalize();
    let mut first = Sha256::new().chain_update(password).chain_update(salt);
    first.update(repeated(&alternate, password.len()));
    let mut length = password.len();
    while length > 0 {
        if length & 1 == 1 {
            first.update(alternate);
        } else {
            first.update(password);
        }
        length >>= 1;
    }
    let mut current = first.finalize();
    let mut password_digest = Sha256::new();
    for _ in 0..password.len() {
        password_digest.update(password);
    }
    let p = repeated(&password_digest.finalize(), password.len());
    let mut salt_digest = Sha256::new();
    for _ in 0..16 + usize::from(current.first().copied().unwrap_or(0)) {
        salt_digest.update(salt);
    }
    let s = repeated(&salt_digest.finalize(), salt.len());
    for round in 0..rounds {
        let mut next = Sha256::new();
        if round % 2 == 1 {
            next.update(&p);
        } else {
            next.update(current);
        }
        if round % 3 != 0 {
            next.update(&s);
        }
        if round % 7 != 0 {
            next.update(&p);
        }
        if round % 2 == 1 {
            next.update(current);
        } else {
            next.update(&p);
        }
        current = next.finalize();
    }
    encode(&current)
}

fn encode(digest: &[u8]) -> Vec<u8> {
    const GROUPS: [(usize, usize, usize); 10] = [
        (0, 10, 20),
        (21, 1, 11),
        (12, 22, 2),
        (3, 13, 23),
        (24, 4, 14),
        (15, 25, 5),
        (6, 16, 26),
        (27, 7, 17),
        (18, 28, 8),
        (9, 19, 29),
    ];
    let byte = |index: usize| u32::from(digest.get(index).copied().unwrap_or(0));
    let mut out = Vec::with_capacity(43);
    let mut push = |mut word: u32, count: usize| {
        for _ in 0..count {
            out.push(
                CRYPT
                    .get(usize::try_from(word & 0x3f).unwrap_or(0))
                    .copied()
                    .unwrap_or(b'.'),
            );
            word >>= 6;
        }
    };
    for (a, b, c) in GROUPS {
        push((byte(a) << 16) | (byte(b) << 8) | byte(c), 4);
    }
    push((byte(31) << 8) | byte(30), 3);
    out
}

#[cfg(test)]
mod tests {
    use super::{native, sha256_crypt};

    #[test]
    fn native_hashes_match_the_server() {
        assert_eq!(
            native("secret"),
            "*14E65567ABDB5135D0CFD9A70B3032C179A49EE7"
        );
    }

    #[test]
    fn sha256_crypt_matches_the_reference() {
        assert_eq!(
            sha256_crypt(b"Hello world!", b"saltstring", 5000),
            b"5B8vYYiY.CVt1RlTTf8KbXBH3hsxY/GNooZaBBGWEc5".to_vec()
        );
    }
}
