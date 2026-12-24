use std::io::{Read, Write};
use std::path::PathBuf;
use std::str::FromStr;

use age::secrecy::{ExposeSecret, SecretBox, SecretString};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chacha20poly1305::aead::{Aead, Generate, Key, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use ember_model::{Node, Value};

const VERSION: u8 = 1;
const CONTEXT: &[u8] = b"ember secret v1";
const NONCE: usize = 24;
const TAG: usize = 16;

const ARMOR: &str = "-----BEGIN AGE ENCRYPTED FILE-----";

#[derive(Clone, Debug)]
pub struct Settings {
    pub recipients: Vec<String>,
    pub key: String,
}

pub struct Unlocked(XChaCha20Poly1305);

impl std::fmt::Debug for Unlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Unlocked")
    }
}

pub fn settings(node: &Node) -> Result<Settings, String> {
    let Value::Map(map) = &node.value else {
        return Err(format!(
            "{}: `secrets` must be a map with `recipients` and `key`",
            node.origin
        ));
    };
    let mut recipients = None;
    let mut key = None;
    for (name, value) in map {
        match (name.as_str(), &value.value) {
            ("recipients", Value::List(items)) if !items.is_empty() => {
                let mut found = Vec::new();
                for item in items {
                    match &item.value {
                        Value::Str(text) => found.push(text.clone()),
                        _ => return Err(format!("{}: a recipient must be text", item.origin)),
                    }
                }
                recipients = Some(found);
            }
            ("key", Value::Str(text)) if text.trim_start().starts_with(ARMOR) => {
                key = Some(text.clone());
            }
            ("recipients" | "key", _) => {
                return Err(format!(
                    "{}: `secrets.{name}` is not what `ember secrets init` writes",
                    value.origin
                ));
            }
            (other, _) => {
                return Err(format!(
                    "{}: unknown setting `secrets.{other}`",
                    value.origin
                ));
            }
        }
    }
    let missing = |name: &str| format!("{}: `secrets` has no `{name}`", node.origin);
    Ok(Settings {
        recipients: recipients.ok_or_else(|| missing("recipients"))?,
        key: key.ok_or_else(|| missing("key"))?,
    })
}

pub fn well_formed(text: &str) -> bool {
    parts(text).is_some()
}

fn parts(text: &str) -> Option<(XNonce, Vec<u8>)> {
    let compact: String = text.split_whitespace().collect();
    let bytes = STANDARD.decode(compact).ok()?;
    let (version, rest) = bytes.split_first()?;
    let (nonce, sealed) = rest.split_at_checked(NONCE)?;
    (*version == VERSION && sealed.len() >= TAG)
        .then(|| {
            XNonce::try_from(nonce)
                .ok()
                .map(|nonce| (nonce, sealed.to_vec()))
        })
        .flatten()
}

impl Unlocked {
    pub fn encrypt(&self, plain: &str) -> Result<String, String> {
        let nonce = XNonce::generate();
        let sealed = self
            .0
            .encrypt(
                &nonce,
                Payload {
                    msg: plain.as_bytes(),
                    aad: CONTEXT,
                },
            )
            .map_err(|_| "cannot encrypt the value".to_owned())?;
        let mut bytes = vec![VERSION];
        bytes.extend_from_slice(&nonce);
        bytes.extend_from_slice(&sealed);
        Ok(STANDARD.encode(bytes))
    }

    pub fn decrypt(&self, text: &str) -> Result<String, String> {
        let (nonce, sealed) = parts(text).ok_or("this is not an encrypted value")?;
        let plain = self
            .0
            .decrypt(
                &nonce,
                Payload {
                    msg: &sealed,
                    aad: CONTEXT,
                },
            )
            .map_err(|_| {
                "this value was not encrypted with this project's key, or it is damaged".to_owned()
            })?;
        String::from_utf8(plain).map_err(|_| "the decrypted value is not text".to_owned())
    }
}

pub fn unlock(settings: &Settings, terminal: Terminal) -> Result<Unlocked, String> {
    let key = open_key(settings, terminal)?;
    let cipher = XChaCha20Poly1305::new_from_slice(key.expose_secret())
        .map_err(|_| "the project key in ember.yml is damaged".to_owned())?;
    Ok(Unlocked(cipher))
}

fn open_key(settings: &Settings, terminal: Terminal) -> Result<SecretBox<[u8]>, String> {
    let path = identity_file()?;
    let shown = path.display().to_string();
    let identities = age::IdentityFile::from_file(shown.clone())
        .map_err(|error| format!("cannot read `{shown}`: {error}"))?
        .with_callbacks(terminal)
        .into_identities()
        .map_err(|error| format!("cannot use the identities in `{shown}`: {error}"))?;
    let armored = age::armor::ArmoredReader::new(settings.key.as_bytes());
    let decryptor = age::Decryptor::new(armored)
        .map_err(|error| format!("the project key in ember.yml is damaged: {error}"))?;
    let mut reader = decryptor
        .decrypt(identities.iter().map(|identity| identity.as_ref() as &dyn age::Identity))
        .map_err(|error| match error {
            age::DecryptError::NoMatchingKeys => format!(
                "none of the identities in `{shown}` can open the project key\n  hint: someone who can must add your recipient with `ember secrets recipients`"
            ),
            other => format!("cannot open the project key: {other}"),
        })?;
    let mut key = Vec::new();
    reader
        .read_to_end(&mut key)
        .map_err(|error| format!("cannot open the project key: {error}"))?;
    Ok(SecretBox::from(key.into_boxed_slice()))
}

fn identity_file() -> Result<PathBuf, String> {
    let path = match std::env::var_os("EMBER_AGE_IDENTITY") {
        Some(path) => PathBuf::from(path),
        None => std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .ok_or("cannot find the configuration directory: HOME is not set")?
            .join("ember/age/keys.txt"),
    };
    if path.is_file() {
        return Ok(path);
    }
    Err(format!(
        "no age identity at `{}`\n  hint: put your identity there or set EMBER_AGE_IDENTITY; for a YubiKey, write it with `age-plugin-yubikey --identity`",
        path.display()
    ))
}

pub fn init(recipients: &[String], terminal: Terminal) -> Result<Settings, String> {
    let key = Key::<XChaCha20Poly1305>::generate();
    Ok(Settings {
        recipients: recipients.to_vec(),
        key: seal(key.as_slice(), recipients, terminal)?,
    })
}

pub fn reseal(
    settings: &Settings,
    recipients: &[String],
    terminal: Terminal,
) -> Result<Settings, String> {
    let key = open_key(settings, terminal)?;
    Ok(Settings {
        recipients: recipients.to_vec(),
        key: seal(key.expose_secret(), recipients, terminal)?,
    })
}

fn seal(key: &[u8], recipients: &[String], terminal: Terminal) -> Result<String, String> {
    let mut plugins: Vec<age::plugin::Recipient> = Vec::new();
    let mut boxed: Vec<Box<dyn age::Recipient>> = Vec::new();
    for text in recipients {
        if let Ok(recipient) = age::pq::Recipient::from_str(text) {
            boxed.push(Box::new(recipient));
        } else if let Ok(recipient) = age::plugin::Recipient::from_str(text) {
            plugins.push(recipient);
        } else {
            return Err(format!(
                "`{text}` is not an age recipient\n  hint: use a post-quantum key (`age-keygen -pq`, then `age-keygen -y`) or a plugin recipient such as one from `age-plugin-yubikey --list`"
            ));
        }
    }
    let mut names: Vec<&str> = plugins.iter().map(age::plugin::Recipient::plugin).collect();
    names.sort_unstable();
    names.dedup();
    for name in names {
        let plugin = age::plugin::RecipientPluginV1::new(name, &plugins, &[], terminal)
            .map_err(|error| format!("cannot use the age plugin `{name}`: {error}"))?;
        boxed.push(Box::new(plugin));
    }
    let encryptor =
        age::Encryptor::with_recipients(boxed.iter().map(|recipient| recipient.as_ref()))
            .map_err(|error| format!("cannot encrypt the project key: {error}"))?;
    let failed = |error: std::io::Error| format!("cannot encrypt the project key: {error}");
    let output = age::armor::ArmoredWriter::wrap_output(Vec::new(), age::armor::Format::AsciiArmor)
        .map_err(failed)?;
    let mut writer = encryptor.wrap_output(output).map_err(failed)?;
    writer.write_all(key).map_err(failed)?;
    let armored = writer
        .finish()
        .and_then(age::armor::ArmoredWriter::finish)
        .map_err(failed)?;
    String::from_utf8(armored).map_err(|_| "the armored project key is not text".to_owned())
}

pub fn block(settings: &Settings) -> String {
    let mut text = "secrets:\n  recipients:\n".to_owned();
    for recipient in &settings.recipients {
        text.push_str(&format!("    - {recipient}\n"));
    }
    text.push_str("  key: |\n");
    for line in settings.key.lines() {
        text.push_str(&format!("    {line}\n"));
    }
    text
}

pub fn replace_block(file: &str, block: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    let mut placed = false;
    for line in file.split_inclusive('\n') {
        let top = !line.starts_with([' ', '\t']) && !line.trim().is_empty();
        if top {
            inside = line.starts_with("secrets:");
            if inside {
                out.push_str(block);
                placed = true;
                continue;
            }
        }
        if !inside {
            out.push_str(line);
        }
    }
    if !placed {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(block);
    }
    out
}

#[derive(Clone, Copy)]
pub struct Terminal {
    pub tell: fn(&str),
    pub line: fn(&str) -> Option<String>,
    pub hidden: fn(&str) -> Option<String>,
}

impl age::Callbacks for Terminal {
    fn display_message(&self, message: &str) {
        (self.tell)(message);
    }

    fn confirm(&self, message: &str, yes: &str, no: Option<&str>) -> Option<bool> {
        let choices = no.map_or_else(|| format!("[{yes}]"), |no| format!("[{yes}/{no}]"));
        let answer = (self.line)(&format!("{message} {choices} "))?;
        Some(answer.is_empty() || answer.eq_ignore_ascii_case(yes))
    }

    fn request_public_string(&self, description: &str) -> Option<String> {
        (self.line)(&format!("{description} "))
    }

    fn request_passphrase(&self, description: &str) -> Option<SecretString> {
        (self.hidden)(&format!("{description} ")).map(SecretString::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SILENT: Terminal = Terminal {
        tell: |_| {},
        line: |_| None,
        hidden: |_| None,
    };

    fn opened(settings: &Settings, identity: &dyn age::Identity) -> Unlocked {
        let armored = age::armor::ArmoredReader::new(settings.key.as_bytes());
        let mut key = Vec::new();
        age::Decryptor::new(armored)
            .unwrap()
            .decrypt(std::iter::once(identity))
            .unwrap()
            .read_to_end(&mut key)
            .unwrap();
        Unlocked(XChaCha20Poly1305::new_from_slice(&key).unwrap())
    }

    #[test]
    fn values_encrypted_with_the_project_key_open_for_every_recipient() {
        let first = age::pq::Identity::generate();
        let second = age::pq::Identity::generate();
        let recipients = [
            first.to_public().to_string(),
            second.to_public().to_string(),
        ];
        let settings = init(&recipients, SILENT).unwrap();
        let sealed = opened(&settings, &first).encrypt("s3cret").unwrap();
        assert!(well_formed(&sealed));
        assert!(sealed.len() < 100, "{sealed}");
        let wrapped: String = sealed
            .as_bytes()
            .chunks(40)
            .map(|chunk| format!("{}\n", std::str::from_utf8(chunk).unwrap()))
            .collect();
        assert_eq!(
            opened(&settings, &second).decrypt(&wrapped).unwrap(),
            "s3cret"
        );
        let other = init(&recipients[..1], SILENT).unwrap();
        assert_eq!(
            opened(&other, &first).decrypt(&sealed).unwrap_err(),
            "this value was not encrypted with this project's key, or it is damaged"
        );
        assert!(!well_formed("s3cret"));
        let error = seal(b"x", &["nope".to_owned()], SILENT).unwrap_err();
        assert!(
            error.starts_with("`nope` is not an age recipient"),
            "{error}"
        );
    }

    #[test]
    fn the_secrets_block_replaces_the_old_one_and_keeps_the_rest() {
        let settings = Settings {
            recipients: vec!["age1a".to_owned()],
            key: "-----BEGIN AGE ENCRYPTED FILE-----\nabc\n-----END AGE ENCRYPTED FILE-----\n"
                .to_owned(),
        };
        let block = block(&settings);
        let file = "id: x\nsecrets:\n  recipients: [age1old]\n  key: |\n    old\n\n# packages\nmodules:\n  a: {path: a}\n";
        assert_eq!(
            replace_block(file, &block),
            format!("id: x\n{block}# packages\nmodules:\n  a: {{path: a}}\n")
        );
        assert_eq!(replace_block("id: x", &block), format!("id: x\n{block}"));
    }
}
