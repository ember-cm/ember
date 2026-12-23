use wasmtime::component::ResourceTable;
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

use crate::bindings::ember::module::host::{self, FileInfo, Output, Response};

pub struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    purpose: &'static str,
}

impl State {
    pub fn sealed(purpose: &'static str) -> Self {
        Self {
            wasi: WasiCtxBuilder::new().build(),
            table: ResourceTable::new(),
            purpose,
        }
    }

    fn refused<T>(&self, capability: &str) -> Result<T, String> {
        Err(format!(
            "`{capability}` is not available while {}",
            self.purpose
        ))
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

impl host::Host for State {
    fn read_file(&mut self, _path: String) -> Result<Vec<u8>, String> {
        self.refused("read-file")
    }

    fn stat(&mut self, _path: String) -> Result<Option<FileInfo>, String> {
        self.refused("stat")
    }

    fn write_file(
        &mut self,
        _path: String,
        _content: Vec<u8>,
        _mode: Option<u32>,
    ) -> Result<(), String> {
        self.refused("write-file")
    }

    fn remove(&mut self, _path: String) -> Result<bool, String> {
        self.refused("remove")
    }

    fn run(&mut self, _argv: Vec<String>, _stdin: Option<Vec<u8>>) -> Result<Output, String> {
        self.refused("run")
    }

    fn api(
        &mut self,
        _socket: String,
        _method: String,
        _path: String,
        _headers: Vec<(String, String)>,
        _body: Vec<u8>,
    ) -> Result<Response, String> {
        self.refused("api")
    }

    fn log(&mut self, _message: String) {}
}

impl crate::bindings::ember::module::types::Host for State {}
