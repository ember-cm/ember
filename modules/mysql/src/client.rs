use std::io::{Read, Write};

use ember_module::{Connection, Error, Result};

const LONG_PASSWORD: u32 = 0x1;
const PROTOCOL_41: u32 = 0x200;
const TRANSACTIONS: u32 = 0x2000;
const SECURE_CONNECTION: u32 = 0x8000;
const PLUGIN_AUTH: u32 = 0x8_0000;
const NO_BACKSLASH_ESCAPES: u16 = 0x200;
const UTF8MB4: u8 = 45;
const MAX_PACKET: usize = 0xff_ffff;

pub type Row = Vec<Option<Vec<u8>>>;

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
    pub fn connect(address: &str) -> Result<Self> {
        let mut client = Self {
            stream: ember_module::connect(address)?,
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
        reader.until_nul()?;
        reader.take(4 + 8 + 1)?;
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
        reader.take(plugin_data.saturating_sub(8).max(13))?;
        let plugin = reader.until_nul().unwrap_or_default().to_vec();
        let mut response = Vec::new();
        let flags = LONG_PASSWORD | PROTOCOL_41 | TRANSACTIONS | SECURE_CONNECTION | PLUGIN_AUTH;
        response.extend_from_slice(&flags.to_le_bytes());
        response.extend_from_slice(&0x0100_0000_u32.to_le_bytes());
        response.push(UTF8MB4);
        response.extend_from_slice(&[0; 23]);
        response.extend_from_slice(b"root\0");
        response.push(0);
        response.extend_from_slice(&plugin);
        response.push(0);
        client.send(&response)?;
        client.authenticate()?;
        Ok(client)
    }

    fn authenticate(&mut self) -> Result<()> {
        loop {
            let packet = self.receive()?;
            match packet.first() {
                Some(0x00) => return Ok(()),
                Some(0xff) => return Err(server_error(&packet)),
                Some(0xfe) => self.send(&[])?,
                Some(0x01) => match packet.get(1) {
                    Some(3) => {}
                    Some(4) => self.send(&[0])?,
                    _ => return Err(broken("login answer")),
                },
                _ => return Err(broken("login answer")),
            }
        }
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
    use super::{identifier, quote};

    #[test]
    fn values_and_names_are_quoted_for_both_escape_modes() {
        assert_eq!(quote("it's \\ \n", false), "'it\\'s \\\\ \\n'");
        assert_eq!(quote("it's \\", true), "'it''s \\'");
        assert_eq!(identifier("a`b"), "`a``b`");
    }
}
