//! Runs external modules as WebAssembly components.

mod convert;
mod host;

use std::sync::Arc;
use std::time::Duration;

use ember_protocol::Data;
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store};

mod bindings {
    wasmtime::component::bindgen!({ path: "wit", world: "module" });
}

use bindings::Module;

pub use convert::reply;

const TICK: Duration = Duration::from_millis(100);
const VALIDATE_TICKS: u64 = 30;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub field: String,
    pub message: String,
    pub hint: Option<String>,
}

#[derive(Clone)]
pub struct Runtime {
    engine: Engine,
    linker: Arc<Linker<host::State>>,
}

impl std::fmt::Debug for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Runtime")
    }
}

#[derive(Clone)]
pub struct Code {
    component: Component,
}

impl std::fmt::Debug for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Code")
    }
}

impl Runtime {
    pub fn new() -> Result<Self, String> {
        let mut config = Config::new();
        config.epoch_interruption(true);
        let engine = Engine::new(&config)
            .map_err(|error| format!("cannot start the module runtime: {error}"))?;
        let mut linker = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)
            .and_then(|()| Module::add_to_linker::<_, HasSelf<_>>(&mut linker, |state| state))
            .map_err(|error| format!("cannot start the module runtime: {error}"))?;
        let ticker = engine.weak();
        std::thread::spawn(move || {
            while let Some(engine) = ticker.upgrade() {
                engine.increment_epoch();
                drop(engine);
                std::thread::sleep(TICK);
            }
        });
        Ok(Self {
            engine,
            linker: Arc::new(linker),
        })
    }

    #[cfg(feature = "compile")]
    pub fn compile(&self, wasm: &[u8]) -> Result<Code, String> {
        Component::new(&self.engine, wasm)
            .map(|component| Code { component })
            .map_err(|error| format!("is not a valid module: {error:#}"))
    }

    pub fn validate(&self, code: &Code, module: &str, args: Data) -> Result<Vec<Problem>, String> {
        let mut store = Store::new(&self.engine, host::State::sealed("checking arguments"));
        store.set_epoch_deadline(VALIDATE_TICKS);
        let instance = Module::instantiate(&mut store, &code.component, &self.linker)
            .map_err(|error| format!("cannot start the module: {error:#}"))?;
        let problems = instance
            .call_validate(&mut store, module, &convert::value(args))
            .map_err(|error| format!("the module failed while checking arguments: {error:#}"))?;
        Ok(problems
            .into_iter()
            .map(|problem| Problem {
                field: problem.field,
                message: problem.message,
                hint: problem.hint,
            })
            .collect())
    }
}
