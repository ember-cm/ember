//! Runs external modules as WebAssembly components.

mod convert;
mod host;
mod load;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ember_modules::file::Overlay;
use ember_protocol::{Data, Grants, Reply};
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store};

mod bindings {
    wasmtime::component::bindgen!({
        path: "wit",
        world: "module",
        with: { "ember:module/host.connection": crate::host::Connection },
    });
}

use bindings::Module;

pub use load::hash;

const TICK: Duration = Duration::from_millis(100);
const VALIDATE_TICKS: u64 = 30;
const RUN_TICKS: u64 = 1 << 40;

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

fn config() -> Config {
    let mut config = Config::new();
    config.epoch_interruption(true);
    config
}

#[cfg(feature = "compile")]
pub struct Compiler {
    engine: Engine,
}

#[cfg(feature = "compile")]
impl std::fmt::Debug for Compiler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Compiler")
    }
}

#[cfg(feature = "compile")]
impl Compiler {
    pub fn for_arch(arch: &str) -> Result<Self, String> {
        let mut config = config();
        config
            .target(&format!("{arch}-unknown-linux-musl"))
            .map_err(|error| format!("cannot compile modules for `{arch}`: {error:#}"))?;
        Engine::new(&config)
            .map(|engine| Self { engine })
            .map_err(|error| format!("cannot compile modules for `{arch}`: {error:#}"))
    }

    pub fn fingerprint(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.engine
            .precompile_compatibility_hash()
            .hash(&mut hasher);
        format!("{:016x}", hasher.finish())
    }

    pub fn precompile(&self, wasm: &[u8]) -> Result<Vec<u8>, String> {
        self.engine
            .precompile_component(wasm)
            .map_err(|error| format!("is not a valid module: {error:#}"))
    }
}

impl Runtime {
    pub fn new() -> Result<Self, String> {
        let engine = Engine::new(&config())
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
        let mut store = Store::new(
            &self.engine,
            host::State::new(host::Mode::Sealed("checking arguments")),
        );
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

#[derive(Debug)]
pub struct Call<'a> {
    pub code: &'a str,
    pub module: &'a str,
    pub args: Data,
    pub check: bool,
    pub grants: Grants,
}

#[derive(Debug)]
pub enum Ran {
    Missing,
    Done(Result<Reply, String>),
}

struct Loaded {
    store: Store<host::State>,
    instance: Module,
}

pub struct Modules {
    runtime: Runtime,
    loaded: HashMap<String, Loaded>,
}

impl std::fmt::Debug for Modules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Modules")
            .field("loaded", &self.loaded.len())
            .finish()
    }
}

impl Modules {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            runtime: Runtime::new()?,
            loaded: HashMap::new(),
        })
    }

    pub fn run(&mut self, dir: &Path, call: Call<'_>, overlay: &mut Overlay) -> Ran {
        if !self.loaded.contains_key(call.code) {
            let bytes = match std::fs::read(dir.join(call.code)) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ran::Missing,
                Err(error) => {
                    return Ran::Done(Err(format!("cannot read the module code: {error}")));
                }
            };
            match self.start(&bytes, call.code) {
                Ok(loaded) => {
                    self.loaded.insert(call.code.to_owned(), loaded);
                }
                Err(message) => return Ran::Done(Err(message)),
            }
        }
        let Some(loaded) = self.loaded.get_mut(call.code) else {
            return Ran::Done(Err("the module code is not loaded".to_owned()));
        };
        loaded.store.data_mut().mode = host::Mode::Granted(host::Granted {
            grants: call.grants,
            check: call.check,
            overlay: std::mem::take(overlay),
        });
        loaded.store.set_epoch_deadline(RUN_TICKS);
        let result = loaded.instance.call_run(
            &mut loaded.store,
            call.module,
            &convert::value(call.args),
            call.check,
        );
        if let host::Mode::Granted(granted) = std::mem::replace(
            &mut loaded.store.data_mut().mode,
            host::Mode::Sealed("between tasks"),
        ) {
            *overlay = granted.overlay;
        }
        Ran::Done(match result {
            Ok(Ok(outcome)) => convert::reply(outcome),
            Ok(Err(message)) => Err(message),
            Err(error) => {
                self.loaded.remove(call.code);
                Err(format!("the module stopped: {error:#}"))
            }
        })
    }

    fn start(&self, bytes: &[u8], sha256: &str) -> Result<Loaded, String> {
        let code = self.runtime.load(bytes, sha256)?;
        let mut store = Store::new(
            &self.runtime.engine,
            host::State::new(host::Mode::Sealed("between tasks")),
        );
        store.set_epoch_deadline(RUN_TICKS);
        let instance = Module::instantiate(&mut store, &code.component, &self.runtime.linker)
            .map_err(|error| format!("cannot start the module: {error:#}"))?;
        Ok(Loaded { store, instance })
    }
}
