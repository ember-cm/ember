use sha_crypt::{Params, sha256_crypt, sha512_crypt};

const ALPHABET: &[u8; 64] = b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

const SHA512_GROUPS: [(usize, usize, usize); 21] = [
    (0, 21, 42),
    (22, 43, 1),
    (44, 2, 23),
    (3, 24, 45),
    (25, 46, 4),
    (47, 5, 26),
    (6, 27, 48),
    (28, 49, 7),
    (50, 8, 29),
    (9, 30, 51),
    (31, 52, 10),
    (53, 11, 32),
    (12, 33, 54),
    (34, 55, 13),
    (56, 14, 35),
    (15, 36, 57),
    (37, 58, 16),
    (59, 17, 38),
    (18, 39, 60),
    (40, 61, 19),
    (62, 20, 41),
];

const SHA256_GROUPS: [(usize, usize, usize); 10] = [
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

pub(crate) fn hash(
    kind: &str,
    password: &str,
    salt: &str,
    rounds: Option<u32>,
) -> Result<String, String> {
    let salt: String = salt.chars().take(16).collect();
    let params = match rounds {
        Some(rounds) => {
            Params::new(rounds).map_err(|_| format!("invalid number of rounds: {rounds}"))?
        }
        None => Params::default(),
    };
    let prefix = match rounds {
        Some(rounds) => format!("rounds={rounds}$"),
        None => String::new(),
    };
    let encoded = match kind {
        "sha512" | "sha512_crypt" => {
            let digest = sha512_crypt(password.as_bytes(), salt.as_bytes(), params);
            let mut out = encode(&digest, &SHA512_GROUPS);
            push(&mut out, u32::from(byte(&digest, 63)), 2);
            format!("$6${prefix}{salt}${out}")
        }
        "sha256" | "sha256_crypt" => {
            let digest = sha256_crypt(password.as_bytes(), salt.as_bytes(), params);
            let mut out = encode(&digest, &SHA256_GROUPS);
            push(
                &mut out,
                (u32::from(byte(&digest, 31)) << 8) | u32::from(byte(&digest, 30)),
                3,
            );
            format!("$5${prefix}{salt}${out}")
        }
        other => {
            return Err(format!(
                "unsupported hash type `{other}`; use sha512 or sha256"
            ));
        }
    };
    Ok(encoded)
}

fn byte(digest: &[u8], index: usize) -> u8 {
    digest.get(index).copied().unwrap_or_default()
}

fn encode(digest: &[u8], groups: &[(usize, usize, usize)]) -> String {
    let mut out = String::new();
    for &(a, b, c) in groups {
        let word = (u32::from(byte(digest, a)) << 16)
            | (u32::from(byte(digest, b)) << 8)
            | u32::from(byte(digest, c));
        push(&mut out, word, 4);
    }
    out
}

fn push(out: &mut String, mut word: u32, count: usize) {
    for _ in 0..count {
        let index = usize::try_from(word & 0x3f).unwrap_or_default();
        out.push(char::from(ALPHABET.get(index).copied().unwrap_or(b'.')));
        word >>= 6;
    }
}

pub(crate) fn salt_alphabet() -> &'static [u8; 64] {
    ALPHABET
}

#[cfg(test)]
mod tests {
    use super::hash;

    #[test]
    fn matches_glibc_crypt() {
        assert_eq!(
            hash("sha512", "secret", "1234", None).unwrap(),
            "$6$1234$BOQxvdWQLiwqeprXopN3zwgtru88iFri8OqnE4rZ5mFJvVNoLRye.w8ZXS/seM0vL4vsZ9IlyVxasvGWD77DS."
        );
        assert_eq!(
            hash("sha256", "secret", "saltsalt", None).unwrap(),
            "$5$saltsalt$0IyaXrmV7.sGNS6tirgqHLqX/G.FBvgkYA.lpPdS5sA"
        );
    }
}
