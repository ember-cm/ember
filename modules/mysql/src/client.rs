use std::io::{Read, Write};

use ember_module::{Connection, Error, Result};
use getrandom::SysRng;
use rsa::pkcs8::DecodePublicKey;
use rsa::{Oaep, PublicKey};
use sha1::Sha1;
use sha2::{Digest, Sha256};

const LONG_PASSWORD: u32 = 0x1;
const PROTOCOL_41: u32 = 0x200;
const TRANSACTIONS: u32 = 0x2000;
const SECURE_CONNECTION: u32 = 0x8000;
const PLUGIN_AUTH: u32 = 0x8_0000;
const NO_BACKSLASH_ESCAPES: u16 = 0x200;
const UTF8MB4: u8 = 45;
const MAX_PACKET: usize = 0xff_ffff;

pub type Row = Vec<Option<Vec<u8>>>;

pub struct Login<'a> {
    pub address: &'a str,
    pub user: &'a str,
    pub password: Option<&'a str>,
}

pub struct Client {
    stream: Connection,
    sequence: u8,
    status: u16,
}

fn broken(what: &str) -> Error {
    Error::failed(format!("the server sent a broken {what}"))
}

struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    fn byte(&mut self) -> Result<u8> {
        let (first, rest) = self.data.split_first().ok_or_else(|| broken("packet"))?;
        self.data = rest;
        Ok(*first)
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        if count > self.data.len() {
            return Err(broken("packet"));
        }
        let (taken, rest) = self.data.split_at(count);
        self.data = rest;
        Ok(taken)
    }

    fn number(&mut self, bytes: usize) -> Result<u64> {
        Ok(self
            .take(bytes)?
            .iter()
            .rev()
            .fold(0, |value, byte| (value << 8) | u64::from(*byte)))
    }

    fn until_nul(&mut self) -> Result<&'a [u8]> {
        let end = self
            .data
            .iter()
            .position(|byte| *byte == 0)
            .ok_or_else(|| broken("packet"))?;
        let text = self.take(end)?;
        self.byte()?;
        Ok(text)
    }

    fn length(&mut self) -> Result<Option<u64>> {
        Ok(Some(match self.byte()? {
            0xfb => return Ok(None),
            0xfc => self.number(2)?,
            0xfd => self.number(3)?,
            0xfe => self.number(8)?,
            small => u64::from(small),
        }))
    }

    fn text(&mut self) -> Result<Option<&'a [u8]>> {
        match self.length()? {
            None => Ok(None),
            Some(length) => {
                let length = usize::try_from(length).map_err(|_| broken("row"))?;
                Ok(Some(self.take(length)?))
            }
        }
    }
}

fn server_error(packet: &[u8]) -> Error {
    quiet_error(packet, false)
}

fn quiet_error(packet: &[u8], quiet: bool) -> Error {
    let mut reader = Reader {
        data: packet.get(1..).unwrap_or_default(),
    };
    let code = reader.number(2).unwrap_or(0);
    if quiet {
        return Error::failed(format!(
            "MySQL error {code}; its message is not shown because the statement holds a password"
        ));
    }

    let mut message = reader.data;
    if message.first() == Some(&b'#') {
        message = message.get(6..).unwrap_or_default();
    }
    Error::failed(format!(
        "MySQL error {code}: {}",
        String::from_utf8_lossy(message)
    ))
}

impl Client {
    pub fn connect(login: &Login) -> Result<Self> {
        let mut client = Self {
            stream: ember_module::connect(login.address)?,
            sequence: 0,
            status: 0,
        };
        let greeting = client.receive()?;
        if greeting.first() == Some(&0xff) {
            return Err(server_error(&greeting));
        }
        let mut reader = Reader { data: &greeting };
        if reader.byte()? != 10 {
            return Err(Error::failed("the server speaks an unknown MySQL protocol"));
        }
        supported(reader.until_nul()?)?;
        reader.take(4)?;
        let mut scramble = reader.take(8)?.to_vec();
        reader.take(1)?;
        let lower = reader.number(2)?;
        reader.take(1)?;
        client.status = u16::try_from(reader.number(2)?).unwrap_or(0);
        let upper = reader.number(2)?;
        let capabilities = u32::try_from(lower | (upper << 16)).unwrap_or(0);
        if capabilities & PROTOCOL_41 == 0 || capabilities & PLUGIN_AUTH == 0 {
            return Err(Error::failed("the MySQL server is too old"));
        }
        let plugin_data = usize::from(reader.byte()?);
        reader.take(10)?;
        let rest = reader.take(plugin_data.saturating_sub(8).max(13))?;
        scramble.extend_from_slice(rest.strip_suffix(&[0]).unwrap_or(rest));
        let plugin = String::from_utf8_lossy(reader.until_nul().unwrap_or_default()).into_owned();
        let mut response = Vec::new();
        let flags = LONG_PASSWORD | PROTOCOL_41 | TRANSACTIONS | SECURE_CONNECTION | PLUGIN_AUTH;
        response.extend_from_slice(&flags.to_le_bytes());
        response.extend_from_slice(&0x0100_0000_u32.to_le_bytes());
        response.push(UTF8MB4);
        response.extend_from_slice(&[0; 23]);
        response.extend_from_slice(login.user.as_bytes());
        response.push(0);
        let proof = proof(&plugin, login.password, &scramble);
        response.push(u8::try_from(proof.len()).unwrap_or(0));
        response.extend_from_slice(&proof);
        response.extend_from_slice(plugin.as_bytes());
        response.push(0);
        client.send(&response)?;
        client.authenticate(login, scramble)?;
        Ok(client)
    }

    fn authenticate(&mut self, login: &Login, mut scramble: Vec<u8>) -> Result<()> {
        loop {
            let packet = self.receive()?;
            match packet.first() {
                Some(0x00) => return Ok(()),
                Some(0xff) => return Err(server_error(&packet)),
                Some(0xfe) => {
                    let mut reader = Reader {
                        data: packet.get(1..).unwrap_or_default(),
                    };
                    let plugin = String::from_utf8_lossy(reader.until_nul()?).into_owned();
                    scramble = reader
                        .data
                        .strip_suffix(&[0])
                        .unwrap_or(reader.data)
                        .to_vec();
                    self.send(&proof(&plugin, login.password, &scramble))?;
                }
                Some(0x01) => match packet.get(1) {
                    Some(3) => {}
                    Some(4) => self.send_password(login, &scramble)?,
                    _ => return Err(broken("login answer")),
                },
                _ => return Err(broken("login answer")),
            }
        }
    }

    fn send_password(&mut self, login: &Login, scramble: &[u8]) -> Result<()> {
        let mut clear = login.password.unwrap_or_default().as_bytes().to_vec();
        clear.push(0);
        if login.address.starts_with('/') {
            return self.send(&clear);
        }
        self.send(&[2])?;
        let packet = self.receive()?;
        let key = match packet.split_first() {
            Some((1, pem)) => std::str::from_utf8(pem)
                .ok()
                .and_then(|pem| PublicKey::from_public_key_pem(pem).ok()),
            _ => None,
        }
        .ok_or_else(|| broken("public key"))?;
        for (byte, salt) in clear.iter_mut().zip(scramble.iter().cycle()) {
            *byte ^= salt;
        }
        let sealed = key
            .encrypt(&mut SysRng, Oaep::<Sha1>::new(), &clear)
            .map_err(|error| Error::failed(format!("cannot encrypt the password: {error}")))?;
        self.send(&sealed)
    }

    fn receive(&mut self) -> Result<Vec<u8>> {
        let failed =
            |error: std::io::Error| Error::failed(format!("cannot read from MySQL: {error}"));
        let mut header = [0u8; 4];
        self.stream.read_exact(&mut header).map_err(failed)?;
        let [a, b, c, sequence] = header;
        let length = usize::from(a) | (usize::from(b) << 8) | (usize::from(c) << 16);
        if length == MAX_PACKET {
            return Err(Error::failed("the MySQL answer is too large"));
        }
        self.sequence = sequence.wrapping_add(1);
        let mut packet = vec![0u8; length];
        self.stream.read_exact(&mut packet).map_err(failed)?;
        Ok(packet)
    }

    fn send(&mut self, payload: &[u8]) -> Result<()> {
        if payload.len() >= MAX_PACKET {
            return Err(Error::failed("the MySQL statement is too large"));
        }
        let length = u32::try_from(payload.len()).unwrap_or(0).to_le_bytes();
        let mut packet = Vec::with_capacity(payload.len() + 4);
        packet.extend_from_slice(length.get(..3).unwrap_or_default());
        packet.push(self.sequence);
        packet.extend_from_slice(payload);
        self.sequence = self.sequence.wrapping_add(1);
        self.stream
            .write_all(&packet)
            .map_err(|error| Error::failed(format!("cannot write to MySQL: {error}")))
    }

    pub fn query(&mut self, sql: &str) -> Result<Vec<Row>> {
        self.exchange(sql, false)
    }

    pub fn query_quietly(&mut self, sql: &str) -> Result<Vec<Row>> {
        self.exchange(sql, true)
    }

    fn exchange(&mut self, sql: &str, quiet: bool) -> Result<Vec<Row>> {
        self.sequence = 0;
        let mut payload = vec![0x03];
        payload.extend_from_slice(sql.as_bytes());
        self.send(&payload)?;
        let first = self.receive()?;
        match first.first() {
            Some(0x00) => {
                let mut reader = Reader {
                    data: first.get(1..).unwrap_or_default(),
                };
                reader.length()?;
                reader.length()?;
                self.status = u16::try_from(reader.number(2)?).unwrap_or(self.status);
                return Ok(Vec::new());
            }
            Some(0xff) => return Err(quiet_error(&first, quiet)),
            _ => {}
        }
        let columns = Reader { data: &first }
            .length()?
            .ok_or_else(|| broken("result"))?;
        for _ in 0..columns {
            self.receive()?;
        }
        self.end_of_rows(quiet)?;
        let mut rows = Vec::new();
        loop {
            let packet = self.receive()?;
            match packet.first() {
                Some(0xfe) if packet.len() < 9 => {
                    self.status_from_end(&packet)?;
                    return Ok(rows);
                }
                Some(0xff) => return Err(quiet_error(&packet, quiet)),
                _ => {}
            }
            let mut reader = Reader { data: &packet };
            let mut row = Vec::new();
            for _ in 0..columns {
                row.push(reader.text()?.map(<[u8]>::to_vec));
            }
            rows.push(row);
        }
    }

    fn end_of_rows(&mut self, quiet: bool) -> Result<()> {
        let packet = self.receive()?;
        match packet.first() {
            Some(0xfe) => self.status_from_end(&packet),
            Some(0xff) => Err(quiet_error(&packet, quiet)),
            _ => Err(broken("result")),
        }
    }

    fn status_from_end(&mut self, packet: &[u8]) -> Result<()> {
        let mut reader = Reader {
            data: packet.get(1..).unwrap_or_default(),
        };
        reader.number(2)?;
        self.status = u16::try_from(reader.number(2)?).unwrap_or(self.status);
        Ok(())
    }

    pub fn quote(&self, text: &str) -> String {
        quote(text, self.status & NO_BACKSLASH_ESCAPES != 0)
    }
}

pub fn quote(text: &str, no_backslash_escapes: bool) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('\'');
    for character in text.chars() {
        match character {
            '\'' if no_backslash_escapes => quoted.push_str("''"),
            _ if no_backslash_escapes => quoted.push(character),
            '\0' => quoted.push_str("\\0"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\x1a' => quoted.push_str("\\Z"),
            '\'' | '"' | '\\' => {
                quoted.push('\\');
                quoted.push(character);
            }
            _ => quoted.push(character),
        }
    }
    quoted.push('\'');
    quoted
}

fn supported(version: &[u8]) -> Result<()> {
    if version.windows(7).any(|part| part == b"MariaDB") {
        return Err(Error::failed(
            "the server is MariaDB; the mysql package supports MySQL and Percona Server",
        ));
    }
    Ok(())
}

fn proof(plugin: &str, password: Option<&str>, scramble: &[u8]) -> Vec<u8> {
    let Some(password) = password.filter(|password| !password.is_empty()) else {
        return Vec::new();
    };
    let xor = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| a ^ b).collect();
    match plugin {
        "mysql_native_password" => {
            let once = Sha1::digest(password);
            let twice = Sha1::digest(once);
            xor(
                &once,
                &Sha1::new()
                    .chain_update(scramble)
                    .chain_update(twice)
                    .finalize(),
            )
        }
        "caching_sha2_password" => {
            let once = Sha256::digest(password);
            let twice = Sha256::digest(once);
            xor(
                &once,
                &Sha256::new()
                    .chain_update(twice)
                    .chain_update(scramble)
                    .finalize(),
            )
        }
        _ => Vec::new(),
    }
}

pub fn identifier(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

pub fn text(value: &Option<Vec<u8>>) -> Option<String> {
    value
        .as_ref()
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::{identifier, proof, quote, supported};

    #[test]
    fn mariadb_servers_are_turned_away() {
        assert!(supported(b"5.5.5-10.11.6-MariaDB-0+deb12u1").is_err());
        assert!(supported(b"11.4.2-MariaDB").is_err());
        assert!(supported(b"8.4.3-3").is_ok());
        assert!(supported(b"8.0.40").is_ok());
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn login_proofs_follow_each_plugin() {
        let scramble = b"01234567890123456789";
        assert_eq!(
            hex(&proof("mysql_native_password", Some("secret"), scramble)),
            "7abe1a8776b59e931059451f81e596a60dbbf7a8"
        );
        assert_eq!(
            hex(&proof("caching_sha2_password", Some("secret"), scramble)),
            "1a2da2573c2faa367e2afddb54cdfd11a95ed22eef0167151196a6fc8e3d3813"
        );
        assert!(proof("caching_sha2_password", None, scramble).is_empty());
        assert!(proof("auth_socket", Some("secret"), scramble).is_empty());
    }

    #[test]
    fn values_and_names_are_quoted_for_both_escape_modes() {
        assert_eq!(quote("it's \\ \n", false), "'it\\'s \\\\ \\n'");
        assert_eq!(quote("it's \\", true), "'it''s \\'");
        assert_eq!(identifier("a`b"), "`a``b`");
    }
}
