use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use ember_modules::access::{self, Denied, Kind};
use ember_modules::file::Overlay;
use ember_protocol::Grants;
use wasmtime::component::{Resource, ResourceTable};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

use crate::bindings::ember::module::host::{self, Error, FileInfo, FileKind, Output, Response};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const IO_TIMEOUT: Duration = Duration::from_secs(60);
const READ_LIMIT: u32 = 64 * 1024;

pub struct Connection {
    address: String,
    stream: Stream,
}

enum Stream {
    Tcp(TcpStream),
    Unix(UnixStream),
}

impl Connection {
    fn open(address: &str) -> Result<Self, Error> {
        let failed = |error: std::io::Error| {
            Error::Failed(format!("cannot connect to `{address}`: {error}"))
        };
        let stream = if address.starts_with('/') {
            let stream = UnixStream::connect(address).map_err(failed)?;
            stream.set_read_timeout(Some(IO_TIMEOUT)).map_err(failed)?;
            stream.set_write_timeout(Some(IO_TIMEOUT)).map_err(failed)?;
            Stream::Unix(stream)
        } else {
            let mut last = None;
            let mut opened = None;
            for target in address.to_socket_addrs().map_err(failed)? {
                match TcpStream::connect_timeout(&target, CONNECT_TIMEOUT) {
                    Ok(stream) => {
                        opened = Some(stream);
                        break;
                    }
                    Err(error) => last = Some(error),
                }
            }
            let stream = opened.ok_or_else(|| {
                failed(last.unwrap_or_else(|| std::io::Error::other("the name has no address")))
            })?;
            stream.set_nodelay(true).map_err(failed)?;
            stream.set_read_timeout(Some(IO_TIMEOUT)).map_err(failed)?;
            stream.set_write_timeout(Some(IO_TIMEOUT)).map_err(failed)?;
            Stream::Tcp(stream)
        };
        Ok(Self {
            address: address.to_owned(),
            stream,
        })
    }

    fn read(&mut self, max: u32) -> std::io::Result<Vec<u8>> {
        let mut buffer = vec![0u8; usize::try_from(max.min(READ_LIMIT)).unwrap_or(0)];
        let read = match &mut self.stream {
            Stream::Tcp(stream) => stream.read(&mut buffer)?,
            Stream::Unix(stream) => stream.read(&mut buffer)?,
        };
        buffer.truncate(read);
        Ok(buffer)
    }

    fn write(&mut self, data: &[u8]) -> std::io::Result<()> {
        match &mut self.stream {
            Stream::Tcp(stream) => stream.write_all(data),
            Stream::Unix(stream) => stream.write_all(data),
        }
    }
}

pub struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    pub(crate) mode: Mode,
}

pub enum Mode {
    Sealed(&'static str),
    Granted(Granted),
}

#[derive(Default)]
pub struct Granted {
    pub grants: Grants,
    pub check: bool,
    pub overlay: Overlay,
}

impl State {
    pub fn new(mode: Mode) -> Self {
        Self {
            wasi: WasiCtxBuilder::new().build(),
            table: ResourceTable::new(),
            mode,
        }
    }

    fn granted(&mut self, capability: &str) -> Result<&mut Granted, Error> {
        match &mut self.mode {
            Mode::Granted(granted) => Ok(granted),
            Mode::Sealed(purpose) => Err(Error::Failed(format!(
                "`{capability}` is not available while {purpose}"
            ))),
        }
    }
}

impl Granted {
    fn path<'a>(&self, path: &'a str, writing: bool) -> Result<&'a Path, Error> {
        if !clean(path) {
            return Err(Error::Failed(format!(
                "`{path}` must be an absolute path without `.` or `..` parts"
            )));
        }
        let allowed = self
            .grants
            .write
            .iter()
            .any(|pattern| matches(pattern, path))
            || (!writing
                && self
                    .grants
                    .read
                    .iter()
                    .any(|pattern| matches(pattern, path)));
        if allowed {
            Ok(Path::new(path))
        } else {
            let capability = if writing { "write" } else { "read" };
            Err(Error::Failed(format!(
                "`{path}` is not covered by the module's `{capability}` capability"
            )))
        }
    }

    fn overlay(&self) -> Option<&Overlay> {
        self.check.then_some(&self.overlay)
    }

    fn overlay_mut(&mut self) -> Option<&mut Overlay> {
        self.check.then_some(&mut self.overlay)
    }

    fn reaches(&self, address: &str) -> Result<(), Error> {
        if address.starts_with('/') && !clean(address) {
            return Err(Error::Failed(format!(
                "`{address}` must be an absolute path without `.` or `..` parts"
            )));
        }
        if self
            .grants
            .connect
            .iter()
            .any(|pattern| matches(pattern, address))
        {
            Ok(())
        } else {
            Err(Error::Failed(format!(
                "`{address}` is not covered by the module's `connect` capability"
            )))
        }
    }

    fn command(&self, argv: &[String]) -> Result<(), Error> {
        let prefixed = |prefix: &Vec<String>| {
            prefix.len() <= argv.len() && prefix.iter().zip(argv).all(|(a, b)| a == b)
        };
        if self.grants.run_while_checking.iter().any(prefixed) {
            return Ok(());
        }
        let shown = argv.join(" ");
        if !self.grants.run.iter().any(prefixed) {
            return Err(Error::Failed(format!(
                "`{shown}` is not covered by the module's `run` capability"
            )));
        }
        if self.check {
            return Err(Error::Failed(format!(
                "`{shown}` is not listed in `run_while_checking`, so it does not run in check mode"
            )));
        }
        Ok(())
    }
}

fn installed(program: &str) -> bool {
    if program.contains('/') {
        return Path::new(program).is_file();
    }
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

fn clean(path: &str) -> bool {
    path.starts_with('/')
        && path
            .split('/')
            .skip(1)
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

pub fn matches(pattern: &str, path: &str) -> bool {
    let pattern: Vec<&str> = pattern.split('/').collect();
    let path: Vec<&str> = path.split('/').collect();
    parts(&pattern, &path)
}

fn parts(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((&"**", rest)) => {
            (0..=path.len()).any(|skip| parts(rest, path.get(skip..).unwrap_or_default()))
        }
        Some((first, rest)) => match path.split_first() {
            Some((name, others)) => part(first.as_bytes(), name.as_bytes()) && parts(rest, others),
            None => false,
        },
    }
}

fn part(pattern: &[u8], name: &[u8]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some((b'*', rest)) => {
            (0..=name.len()).any(|skip| part(rest, name.get(skip..).unwrap_or_default()))
        }
        Some((byte, rest)) => name
            .split_first()
            .is_some_and(|(first, others)| first == byte && part(rest, others)),
    }
}

fn error(denied: Denied) -> Error {
    match denied {
        Denied::Failed(message) => Error::Failed(message),
        Denied::Unknown(message) => Error::Unknown(message),
    }
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl State {
    fn connection(&mut self, connection: &Resource<Connection>) -> Result<&mut Connection, Error> {
        let granted = match &self.mode {
            Mode::Granted(granted) => granted,
            Mode::Sealed(purpose) => {
                return Err(Error::Failed(format!(
                    "connections are not available while {purpose}"
                )));
            }
        };
        let connection = self
            .table
            .get_mut(connection)
            .map_err(|error| Error::Failed(format!("the connection is gone: {error}")))?;
        granted.reaches(&connection.address)?;
        Ok(connection)
    }
}

impl host::HostConnection for State {
    fn read(&mut self, connection: Resource<Connection>, max: u32) -> Result<Vec<u8>, Error> {
        let connection = self.connection(&connection)?;
        let address = connection.address.clone();
        connection
            .read(max)
            .map_err(|error| Error::Failed(format!("cannot read from `{address}`: {error}")))
    }

    fn write(&mut self, connection: Resource<Connection>, data: Vec<u8>) -> Result<(), Error> {
        let connection = self.connection(&connection)?;
        let address = connection.address.clone();
        connection
            .write(&data)
            .map_err(|error| Error::Failed(format!("cannot write to `{address}`: {error}")))
    }

    fn drop(&mut self, connection: Resource<Connection>) -> wasmtime::Result<()> {
        self.table.delete(connection)?;
        Ok(())
    }
}

impl host::Host for State {
    fn connect(&mut self, address: String) -> Result<Resource<Connection>, Error> {
        self.granted("connect")?.reaches(&address)?;
        let connection = Connection::open(&address)?;
        self.table
            .push(connection)
            .map_err(|error| Error::Failed(format!("cannot keep the connection: {error}")))
    }

    fn read_file(&mut self, path: String) -> Result<Option<Vec<u8>>, Error> {
        let granted = self.granted("read-file")?;
        let path = granted.path(&path, false)?;
        access::read(path, granted.overlay()).map_err(error)
    }

    fn stat(&mut self, path: String) -> Result<Option<FileInfo>, Error> {
        let granted = self.granted("stat")?;
        let path = granted.path(&path, false)?;
        let info = access::stat(path, granted.overlay()).map_err(error)?;
        Ok(info.map(|info| FileInfo {
            kind: match info.kind {
                Kind::File => FileKind::File,
                Kind::Directory => FileKind::Directory,
                Kind::Link => FileKind::Link,
                Kind::Other => FileKind::Other,
            },
            mode: info.mode,
            uid: info.uid,
            gid: info.gid,
            size: info.size,
            target: info.target,
        }))
    }

    fn write_file(
        &mut self,
        path: String,
        content: Vec<u8>,
        mode: Option<u32>,
    ) -> Result<(), Error> {
        let granted = self.granted("write-file")?;
        let path = granted.path(&path, true)?;
        access::write(path, &content, mode, granted.overlay_mut()).map_err(error)
    }

    fn remove(&mut self, path: String) -> Result<bool, Error> {
        let granted = self.granted("remove")?;
        let path = granted.path(&path, true)?;
        access::remove(path, granted.overlay_mut()).map_err(error)
    }

    fn run(&mut self, argv: Vec<String>, stdin: Option<Vec<u8>>) -> Result<Output, Error> {
        let granted = self.granted("run")?;
        granted.command(&argv)?;
        let program = argv.first().cloned().unwrap_or_default();
        if granted.check && !installed(&program) {
            return Err(Error::Unknown(format!(
                "`{program}` does not exist yet; a task earlier in the run may install it"
            )));
        }
        let ran = access::run(&argv, stdin.as_deref()).map_err(error)?;
        Ok(Output {
            code: ran.code,
            stdout: ran.stdout,
            stderr: ran.stderr,
        })
    }

    fn api(
        &mut self,
        socket: String,
        method: String,
        path: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Result<Response, Error> {
        let granted = self.granted("api")?;
        if !granted
            .grants
            .api
            .iter()
            .any(|pattern| matches(pattern, &socket))
        {
            return Err(Error::Failed(format!(
                "`{socket}` is not covered by the module's `api` capability"
            )));
        }
        if granted.check && method != "GET" && method != "HEAD" {
            return Err(Error::Failed(format!(
                "`{method}` is not sent in check mode; only GET and HEAD are"
            )));
        }
        let answer = access::api(&socket, &method, &path, &headers, &body).map_err(error)?;
        Ok(Response {
            status: answer.status,
            headers: answer.headers,
            body: answer.body,
        })
    }
}

impl crate::bindings::ember::module::types::Host for State {}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn patterns_match_whole_path_parts() {
        assert!(matches("/etc/mysql/**", "/etc/mysql/conf.d/x.cnf"));
        assert!(matches("/etc/mysql/**", "/etc/mysql"));
        assert!(!matches("/etc/mysql/**", "/etc/mysql2/x"));
        assert!(matches("/etc/*.conf", "/etc/a.conf"));
        assert!(!matches("/etc/*.conf", "/etc/x/a.conf"));
        assert!(matches("/srv/app/compose.yml", "/srv/app/compose.yml"));
        assert!(!matches("/srv/app", "/srv/app/compose.yml"));
        assert!(matches("/srv/**/compose.yml", "/srv/a/b/compose.yml"));
    }
}
