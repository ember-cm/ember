use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;

use crate::bindings::ember::module::host;
use crate::{Error, Result};

pub use crate::bindings::ember::module::host::{FileInfo, FileKind, Output, Response};

impl From<host::Error> for Error {
    fn from(error: host::Error) -> Self {
        match error {
            host::Error::Failed(message) => Self::Failed(message),
            host::Error::Unknown(reason) => Self::Unknown(reason),
        }
    }
}

pub fn read(path: &str) -> Result<Option<Vec<u8>>> {
    Ok(host::read_file(path)?)
}

pub fn stat(path: &str) -> Result<Option<FileInfo>> {
    Ok(host::stat(path)?)
}

pub fn write(path: &str, content: &[u8], mode: Option<u32>) -> Result<()> {
    Ok(host::write_file(path, content, mode)?)
}

pub fn remove(path: &str) -> Result<bool> {
    Ok(host::remove(path)?)
}

pub fn run(argv: &[&str], stdin: Option<&[u8]>) -> Result<Output> {
    let argv: Vec<String> = argv.iter().map(|part| (*part).to_owned()).collect();
    Ok(host::run(&argv, stdin)?)
}

pub fn api(
    socket: &str,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> Result<Response> {
    Ok(host::api(socket, method, path, headers, body)?)
}

pub struct Connection(host::Connection);

pub fn connect(address: &str) -> Result<Connection> {
    Ok(Connection(host::connect(address)?))
}

impl std::io::Read for Connection {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let max = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        let data = self
            .0
            .read(max)
            .map_err(|error| std::io::Error::other(Error::from(error)))?;
        let read = data.len().min(buffer.len());
        if let (Some(target), Some(source)) = (buffer.get_mut(..read), data.get(..read)) {
            target.copy_from_slice(source);
        }
        Ok(read)
    }
}

impl std::io::Write for Connection {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0
            .write(data)
            .map_err(|error| std::io::Error::other(Error::from(error)))?;
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

thread_local! {
    static KEPT: RefCell<HashMap<String, Box<dyn Any>>> = RefCell::new(HashMap::new());
}

pub fn kept<T: 'static, R>(
    key: &str,
    open: impl FnOnce() -> Result<T>,
    work: impl FnOnce(&mut T) -> Result<R>,
) -> Result<R> {
    let found = KEPT
        .with(|kept| kept.borrow_mut().remove(key))
        .and_then(|value| value.downcast::<T>().ok());
    let mut value = match found {
        Some(value) => value,
        None => Box::new(open()?),
    };
    let result = work(&mut value);
    if result.is_ok() {
        KEPT.with(|kept| kept.borrow_mut().insert(key.to_owned(), value));
    }
    result
}
