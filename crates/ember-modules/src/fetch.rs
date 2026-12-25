use ember_protocol::{Change, Text};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use ember_model::{Error, Node, Value};
use ember_protocol::Data;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::args::{fields, secret, text};
use crate::copy::{hash_file, ownership, replace_with};
use crate::file::{Found, Meta, Overlay, Wanted, attributes, follow, look, parent_exists};
use crate::http::{Client, https, no_roots_hint};
use crate::{Outcome, Stop, map};

pub const NAME: &str = "get_url";
const DEFAULT_TIMEOUT: u64 = 30;
const ARGUMENTS: &[&str] = &[
    "url", "dest", "checksum", "force", "mode", "owner", "group", "timeout", "ca_path",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Checksum {
    Sha256(String),
    Sums(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Args {
    pub url: String,
    pub secret: bool,
    pub dest: String,
    pub checksum: Option<Checksum>,
    pub force: bool,
    pub mode: Option<u32>,
    pub owner: Option<String>,
    pub group: Option<String>,
    pub timeout: u64,
    pub ca_path: Option<String>,
}

impl Args {
    fn shown(&self) -> String {
        if self.secret {
            "the secret URL".to_owned()
        } else {
            self.url.clone()
        }
    }
}

pub(crate) fn url(node: &Node, key: &str) -> Result<String, Error> {
    let url = text(node, key)?;
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    match rest {
        Some(rest)
            if !rest.is_empty() && !rest.starts_with('/') && !url.contains(char::is_whitespace) =>
        {
            Ok(url)
        }
        _ => Err(Error::new(
            node.origin.clone(),
            format!("`{key}` must be an http or https address"),
        )),
    }
}

pub(crate) fn checksum(node: &Node) -> Result<Checksum, Error> {
    let value = text(node, "checksum")?;
    let Some((algorithm, rest)) = value.split_once(':') else {
        return Err(Error::new(
            node.origin.clone(),
            "`checksum` must look like `sha256:<hex>` or `sha256:<url of a checksum file>`",
        ));
    };
    if algorithm != "sha256" {
        return Err(Error::new(
            node.origin.clone(),
            format!("`checksum` cannot use `{algorithm}`; only sha256 is supported"),
        ));
    }
    if rest.starts_with("http://") || rest.starts_with("https://") {
        let sums = Node {
            value: Value::Str(rest.to_owned()),
            tag: None,
            origin: node.origin.clone(),
        };
        let sums = url(&sums, "checksum")?;
        if !https(&sums) {
            return Err(Error::new(
                node.origin.clone(),
                "the checksum file must come over https",
            ));
        }
        return Ok(Checksum::Sums(sums));
    }
    let hex = rest.to_ascii_lowercase();
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::new(
            node.origin.clone(),
            "a sha256 checksum has 64 hexadecimal digits",
        ));
    }
    Ok(Checksum::Sha256(hex))
}

pub(crate) fn connection(entries: &ember_model::Map) -> Result<(u64, Option<String>), Error> {
    let timeout = match entries.get("timeout") {
        None => DEFAULT_TIMEOUT,
        Some(node) => match node.value {
            Value::Int(seconds) if (1..=3600).contains(&seconds) => seconds.unsigned_abs(),
            _ => {
                return Err(Error::new(
                    node.origin.clone(),
                    "`timeout` must be a whole number of seconds from 1 to 3600",
                ));
            }
        },
    };
    let ca_path = match entries.get("ca_path") {
        None => None,
        Some(node) => {
            let path = text(node, "ca_path")?;
            if !path.starts_with('/') {
                return Err(Error::new(
                    node.origin.clone(),
                    format!("`ca_path` must be absolute, not `{path}`"),
                ));
            }
            Some(path)
        }
    };
    Ok((timeout, ca_path))
}

pub(crate) fn refuse(module: &str, node: &Node, hints: &[(&str, &str)]) -> Result<(), Error> {
    if let Value::Map(entries) = &node.value {
        for (key, hint) in hints {
            if let Some(value) = entries.get(*key) {
                return Err(Error::new(
                    value.origin.clone(),
                    format!("`{module}` has no argument `{key}`"),
                )
                .hint(*hint));
            }
        }
    }
    Ok(())
}

pub fn from_node(node: &Node) -> Result<Args, Error> {
    refuse(
        NAME,
        node,
        &[
            (
                "validate_certs",
                "certificates are always checked; trust another CA with `ca_path`",
            ),
            ("path", "name the file to write with `dest`"),
            ("sha256sum", "write it as `checksum: sha256:<hex>`"),
        ],
    )?;
    let entries = fields(NAME, node, ARGUMENTS)?;
    let url_node = entries
        .get("url")
        .ok_or_else(|| Error::new(node.origin.clone(), "`get_url` needs `url`"))?;
    let address = url(url_node, "url")?;
    let dest_node = entries
        .get("dest")
        .ok_or_else(|| Error::new(node.origin.clone(), "`get_url` needs `dest`"))?;
    let dest = text(dest_node, "dest")?;
    if !dest.starts_with('/') {
        return Err(Error::new(
            dest_node.origin.clone(),
            format!("`dest` must be absolute, not `{dest}`"),
        ));
    }
    if dest.ends_with('/') {
        return Err(Error::new(
            dest_node.origin.clone(),
            "`dest` must name the file, not a directory",
        ));
    }
    let checksum = entries.get("checksum").map(checksum).transpose()?;
    if !https(&address) && checksum.is_none() {
        return Err(Error::new(
            url_node.origin.clone(),
            "a plain http download needs `checksum`",
        )
        .hint("use https, or add `checksum: sha256:<hex>`"));
    }
    let force = match entries.get("force") {
        None => false,
        Some(Node {
            value: Value::Bool(flag),
            ..
        }) => *flag,
        Some(other) => {
            return Err(Error::new(
                other.origin.clone(),
                "`force` must be true or false",
            ));
        }
    };
    let (timeout, ca_path) = connection(entries)?;
    let owned = ownership(entries, &dest, dest_node, node)?;
    Ok(Args {
        url: address,
        secret: secret(url_node),
        dest,
        checksum,
        force,
        mode: owned.mode,
        owner: owned.owner,
        group: owned.group,
        timeout,
        ca_path,
    })
}

pub(crate) fn name_in_url(url: &str) -> &str {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.rsplit('/').next().unwrap_or(path)
}

pub(crate) fn expected(
    checksum: Option<&Checksum>,
    url: &str,
    client: impl FnOnce() -> Result<Client, String>,
) -> Result<Option<String>, String> {
    match checksum {
        None => Ok(None),
        Some(Checksum::Sha256(hex)) => Ok(Some(hex.clone())),
        Some(Checksum::Sums(sums)) => {
            let listing = client()?.text(sums, sums)?;
            let wanted = name_in_url(url);
            listing
                .lines()
                .find_map(|line| {
                    let (hex, name) = line.trim().split_once(char::is_whitespace)?;
                    let name = name.trim_start().trim_start_matches('*');
                    let name = name.strip_prefix("./").unwrap_or(name);
                    (name == wanted && hex.len() == 64).then(|| hex.to_ascii_lowercase())
                })
                .map(Some)
                .ok_or_else(|| format!("{sums} lists no checksum for `{wanted}`"))
        }
    }
}

pub(crate) fn download(
    client: &Client,
    url: &str,
    shown: &str,
    file: &mut std::fs::File,
) -> Result<(String, u64), String> {
    let response = client.get(url, shown)?;
    let mut body = response.body;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let read = body
            .read(&mut buffer)
            .map_err(|error| format!("cannot download {shown}: {error}"))?;
        if read == 0 {
            break;
        }
        let chunk = buffer.get(..read).unwrap_or_default();
        hasher.update(chunk);
        file.write_all(chunk)
            .map_err(|error| format!("cannot write the download of {shown}: {error}"))?;
        size += read as u64;
    }
    if let Some(length) = response.length
        && length != size
    {
        return Err(format!(
            "the download of {shown} stopped after {size} of {length} bytes"
        ));
    }
    let hex = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok((hex, size))
}

pub(crate) fn run(args: &Args, overlay: Option<&mut Overlay>) -> Result<Outcome, Stop> {
    let path = PathBuf::from(&args.dest);
    let shown_dest = path.display().to_string();
    let shown = args.shown();
    let wanted = Wanted::from_parts(args.owner.as_deref(), args.group.as_deref(), args.mode)?;
    let view = overlay.as_deref();
    let virtual_file = view.is_some_and(|overlay| overlay.recorded(&path));
    let meta = existing(&path, view)?;
    let client = || Client::new(args.timeout, args.ca_path.as_deref(), https(&args.url));
    let expected = expected(args.checksum.as_ref(), &args.url, client)
        .map_err(|error| no_roots_hint(&error, args.ca_path.as_deref()))?;
    let current = match (&meta, virtual_file) {
        (Some(_), false) if expected.is_some() || args.force => Some(hash_file(&path)?),
        _ => None,
    };
    let fetch = match (&meta, &expected) {
        (None, _) => true,
        (Some(_), Some(hex)) => virtual_file || current.as_ref() != Some(hex),
        (Some(_), None) => args.force,
    };
    let mut changes = Vec::new();
    let mut checksum = if fetch { None } else { current.clone() };
    let mut size = None;
    let start = meta.unwrap_or_else(Meta::created);
    let mut actions = Vec::new();
    match overlay {
        Some(overlay) => {
            if fetch && meta.is_some() && expected.is_none() && !virtual_file {
                return Ok(Outcome::unknown(
                    Text::new()
                        .plain("check mode does not download, and ")
                        .name("force")
                        .plain(" compares the file only after downloading it"),
                ));
            }
            if fetch {
                changes.push(Change::add(
                    "download",
                    Text::new().path(&shown).plain(" to ").path(&shown_dest),
                ));
                checksum.clone_from(&expected);
            }
            attributes(&wanted, &path, Some(start), false, &mut actions);
            changes.extend(actions.iter().map(crate::file::Action::describe));
            if !changes.is_empty() {
                overlay.record(&path, Found::File(wanted.over(start)), false);
            }
        }
        None => {
            let mut replaced = false;
            if fetch {
                if meta.is_none() {
                    parent_exists(&path, None)?;
                }
                let client =
                    client().map_err(|error| no_roots_hint(&error, args.ca_path.as_deref()))?;
                let fallback = Meta {
                    mode: Some(0o644),
                    ..Meta::created()
                };
                let target = wanted.over(meta.unwrap_or(fallback));
                let mut got = None;
                replaced = replace_with(&path, target, None, |file| {
                    let (hex, bytes) = download(&client, &args.url, &shown, file)
                        .map_err(|error| no_roots_hint(&error, args.ca_path.as_deref()))?;
                    if let Some(wanted) = &expected
                        && *wanted != hex
                    {
                        return Err(format!(
                            "the download of {shown} has sha256 {hex}, but `checksum` expects {wanted}"
                        ));
                    }
                    let keep = current.as_ref() != Some(&hex);
                    got = Some((hex, bytes));
                    Ok(keep)
                })?;
                if let Some((hex, bytes)) = got {
                    checksum = Some(hex);
                    size = Some(bytes);
                }
                if replaced {
                    changes.push(Change::add(
                        "download",
                        Text::new()
                            .path(&shown)
                            .plain(" to ")
                            .path(&shown_dest)
                            .detail(format!("{} bytes", size.unwrap_or(0))),
                    ));
                }
            }
            if !replaced {
                attributes(&wanted, &path, Some(start), false, &mut actions);
                for action in &actions {
                    action.apply()?;
                }
                changes.extend(actions.iter().map(crate::file::Action::describe));
            }
        }
    }
    let size = size.or_else(|| std::fs::metadata(&path).ok().map(|meta| meta.len()));
    Ok(Outcome {
        changed: !changes.is_empty(),
        failed: false,
        skipped: None,
        changes,
        data: map(vec![
            ("dest", Data::Str(args.dest.clone())),
            ("url", Data::Str(shown)),
            ("checksum", checksum.map_or(Data::Null, Data::Str)),
            (
                "size",
                size.map_or(Data::Null, |size| {
                    Data::Int(i64::try_from(size).unwrap_or(i64::MAX))
                }),
            ),
        ]),
    })
}

fn existing(path: &Path, view: Option<&Overlay>) -> Result<Option<Meta>, Stop> {
    let shown = path.display();
    match look(path, view)? {
        Found::Missing => {
            parent_exists(path, view)?;
            Ok(None)
        }
        Found::File(meta) => Ok(Some(meta)),
        Found::Directory(_) => {
            Err(format!("`{shown}` is a directory; `dest` must name the file").into())
        }
        Found::Link(..) => Err(match follow(path, view)? {
            Found::File(_) => format!("`{shown}` is a link; set `dest` to the file it points to"),
            other => format!("`{shown}` is a link to {}", other.name()),
        }
        .into()),
        Found::Other(_) => Err(format!("`{shown}` is a special file").into()),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use ember_protocol::Data;

    use super::{Args, Checksum, from_node, run};
    use crate::file::Overlay;

    pub(crate) struct Server {
        pub base: String,
        pub hits: Arc<Mutex<HashMap<String, usize>>>,
        pub ca: Option<std::path::PathBuf>,
        _dir: tempfile::TempDir,
    }

    fn respond(
        stream: &mut dyn ReadWrite,
        pages: &HashMap<String, (u16, Vec<u8>, Option<u64>)>,
    ) -> Option<String> {
        let mut reader = BufReader::new(&mut *stream);
        let mut first = String::new();
        reader.read_line(&mut first).ok()?;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).ok()? <= 2 {
                break;
            }
        }
        drop(reader);
        let path = first.split_whitespace().nth(1)?.to_owned();
        let (status, body, length) =
            pages
                .get(&path)
                .cloned()
                .unwrap_or((404, b"missing".to_vec(), None));
        let length = length.unwrap_or(body.len() as u64);
        let location = if (300..400).contains(&status) {
            format!("location: {}\r\n", String::from_utf8_lossy(&body))
        } else {
            String::new()
        };
        let head = format!(
            "HTTP/1.1 {status} X\r\n{location}content-length: {length}\r\nconnection: close\r\n\r\n"
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&body);
        let _ = stream.flush();
        Some(path)
    }

    trait ReadWrite: Read + Write {}
    impl<T: Read + Write> ReadWrite for T {}

    pub(crate) fn serve(pages: Vec<(&str, u16, &[u8], Option<u64>)>, tls: bool) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let pages: HashMap<String, (u16, Vec<u8>, Option<u64>)> = pages
            .into_iter()
            .map(|(path, status, body, length)| (path.to_owned(), (status, body.to_vec(), length)))
            .collect();
        let hits = Arc::new(Mutex::new(HashMap::new()));
        let dir = tempfile::tempdir().unwrap();
        let mut ca = None;
        let config = if tls {
            let made = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
            let path = dir.path().join("ca.pem");
            std::fs::write(&path, made.cert.pem()).unwrap();
            ca = Some(path);
            let key = rustls::pki_types::PrivateKeyDer::try_from(made.signing_key.serialize_der())
                .unwrap();
            Some(Arc::new(
                rustls::ServerConfig::builder_with_provider(Arc::new(
                    rustls::crypto::aws_lc_rs::default_provider(),
                ))
                .with_protocol_versions(rustls::DEFAULT_VERSIONS)
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![made.cert.der().clone()], key)
                .unwrap(),
            ))
        } else {
            None
        };
        let counted = Arc::clone(&hits);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let path = match &config {
                    Some(config) => {
                        let Ok(connection) = rustls::ServerConnection::new(Arc::clone(config))
                        else {
                            continue;
                        };
                        let mut tls = rustls::StreamOwned::new(connection, stream);
                        let path = respond(&mut tls, &pages);
                        tls.conn.send_close_notify();
                        let _ = tls.flush();
                        path
                    }
                    None => respond(&mut stream, &pages),
                };
                if let Some(path) = path {
                    *counted.lock().unwrap().entry(path).or_insert(0) += 1;
                }
            }
        });
        let scheme = if tls { "https" } else { "http" };
        Server {
            base: format!("{scheme}://127.0.0.1:{port}"),
            hits,
            ca,
            _dir: dir,
        }
    }

    impl Server {
        pub(crate) fn hits(&self, path: &str) -> usize {
            self.hits.lock().unwrap().get(path).copied().unwrap_or(0)
        }
    }

    const HELLO_SHA: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    fn args(url: String, dest: &std::path::Path) -> Args {
        Args {
            url,
            secret: false,
            dest: dest.display().to_string(),
            checksum: Some(Checksum::Sha256(HELLO_SHA.to_owned())),
            force: false,
            mode: None,
            owner: None,
            group: None,
            timeout: 5,
            ca_path: None,
        }
    }

    fn field<'a>(data: &'a Data, key: &str) -> &'a Data {
        match data {
            Data::Map(fields) => &fields.iter().find(|(name, _)| name == key).unwrap().1,
            _ => panic!("not a map"),
        }
    }

    #[test]
    fn downloads_once_and_checks_the_checksum() {
        let server = serve(
            vec![
                ("/hello", 200, b"hello", None),
                ("/bad", 200, b"other", None),
            ],
            false,
        );
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("hello.txt");
        let first = run(&args(format!("{}/hello", server.base), &dest), None).unwrap();
        assert!(first.changed);
        assert_eq!(
            first.changes,
            [format!(
                "download {}/hello to {} (5 bytes)",
                server.base,
                dest.display()
            )]
        );
        assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&dest).unwrap().permissions().mode() & 0o7777,
            0o644
        );
        let again = run(&args(format!("{}/hello", server.base), &dest), None).unwrap();
        assert!(!again.changed);
        assert_eq!(
            field(&again.data, "checksum"),
            &Data::Str(HELLO_SHA.to_owned())
        );
        assert_eq!(server.hits("/hello"), 1);
        let bad_dest = dir.path().join("bad.txt");
        let error = run(&args(format!("{}/bad", server.base), &bad_dest), None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("but `checksum` expects"), "{error}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        let error = run(&args(format!("{}/none", server.base), &bad_dest), None)
            .unwrap_err()
            .to_string();
        assert_eq!(
            error,
            format!("{}/none answered with HTTP status 404", server.base)
        );
    }

    #[test]
    fn force_replaces_only_changed_files_and_short_downloads_fail() {
        let server = serve(
            vec![
                ("/hello", 200, b"hello", None),
                ("/short", 200, b"hel", Some(5)),
            ],
            false,
        );
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f");
        std::fs::write(&dest, "hello").unwrap();
        let mut forced = args(format!("{}/hello", server.base), &dest);
        forced.checksum = None;
        forced.force = true;
        assert!(!run(&forced, None).unwrap().changed);
        assert_eq!(server.hits("/hello"), 1);
        std::fs::write(&dest, "old").unwrap();
        assert!(run(&forced, None).unwrap().changed);
        assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
        forced.force = false;
        assert!(!run(&forced, None).unwrap().changed);
        assert_eq!(server.hits("/hello"), 2);
        let mut short = args(format!("{}/short", server.base), &dir.path().join("s"));
        short.checksum = None;
        let error = run(&short, None).unwrap_err().to_string();
        assert!(
            error.contains("stopped after 3 of 5 bytes") || error.contains("cannot download"),
            "{error}"
        );
        assert!(!dir.path().join("s").exists());
    }

    #[test]
    fn check_mode_does_not_download() {
        let server = serve(vec![("/hello", 200, b"hello", None)], false);
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f");
        let mut overlay = Overlay::default();
        let outcome = run(
            &args(format!("{}/hello", server.base), &dest),
            Some(&mut overlay),
        )
        .unwrap();
        assert!(outcome.changed);
        assert!(overlay.recorded(&dest));
        assert!(!dest.exists());
        assert_eq!(server.hits("/hello"), 0);
    }

    #[test]
    fn checksum_files_are_searched_by_the_file_name() {
        let sums = format!("{HELLO_SHA}  hello.tar.gz\n{}  *other\n", "0".repeat(64));
        let server = serve(
            vec![
                ("/v1/hello.tar.gz", 200, b"hello", None),
                ("/v1/SHA256SUMS", 200, sums.as_bytes(), None),
            ],
            false,
        );
        let dir = tempfile::tempdir().unwrap();
        let mut wanted = args(
            format!("{}/v1/hello.tar.gz", server.base),
            &dir.path().join("h"),
        );
        wanted.checksum = Some(Checksum::Sums(format!("{}/v1/SHA256SUMS", server.base)));
        assert!(run(&wanted, None).unwrap().changed);
        wanted.url = format!("{}/v1/missing.tar.gz", server.base);
        let error = run(&wanted, None).unwrap_err().to_string();
        assert!(
            error.ends_with("lists no checksum for `missing.tar.gz`"),
            "{error}"
        );
    }

    #[test]
    fn https_needs_a_trusted_certificate() {
        let server = serve(vec![("/hello", 200, b"hello", None)], true);
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f");
        let mut wanted = args(format!("{}/hello", server.base), &dest);
        wanted.checksum = None;
        wanted.ca_path = Some(dir.path().join("none.pem").display().to_string());
        let error = run(&wanted, None).unwrap_err().to_string();
        assert!(
            error.contains("UnknownIssuer") || error.contains("certificate"),
            "{error}"
        );
        wanted.ca_path = server.ca.as_ref().map(|path| path.display().to_string());
        assert!(run(&wanted, None).unwrap().changed);
        assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
    }

    #[test]
    fn reads_arguments() {
        let parse = |yaml: &str| {
            let node = ember_yaml::load(yaml, "t.yml").unwrap();
            from_node(&node).map_err(|error| error.to_string())
        };
        let ok = parse("url: https://example.com/a.gpg\ndest: /etc/a.gpg\nmode: '0644'\n").unwrap();
        assert_eq!(ok.checksum, None);
        assert_eq!(ok.timeout, 30);
        for (yaml, message) in [
            (
                "url: http://example.com/a\ndest: /a\n",
                "a plain http download needs `checksum`",
            ),
            (
                "url: ftp://example.com/a\ndest: /a\n",
                "`url` must be an http or https address",
            ),
            (
                "url: https://example.com/a\ndest: a\n",
                "`dest` must be absolute, not `a`",
            ),
            (
                "url: https://example.com/a\ndest: /a\nchecksum: md5:abc\n",
                "`checksum` cannot use `md5`; only sha256 is supported",
            ),
            (
                "url: https://example.com/a\ndest: /a\nchecksum: sha256:abc\n",
                "a sha256 checksum has 64 hexadecimal digits",
            ),
            (
                "url: https://example.com/a\ndest: /a\nchecksum: sha256:http://example.com/SUMS\n",
                "the checksum file must come over https",
            ),
            (
                "url: https://example.com/a\ndest: /a\nvalidate_certs: false\n",
                "`get_url` has no argument `validate_certs`",
            ),
        ] {
            let error = parse(yaml).unwrap_err().to_string();
            assert!(error.contains(message), "{yaml}: {error}");
        }
        let sums = parse(
            "url: http://example.com/a\ndest: /a\nchecksum: sha256:https://example.com/SUMS\n",
        )
        .unwrap();
        assert_eq!(
            sums.checksum,
            Some(Checksum::Sums("https://example.com/SUMS".to_owned()))
        );
    }
}
