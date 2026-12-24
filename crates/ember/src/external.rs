use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ember_wasm::{Compiler, Runtime};

#[derive(Clone, Debug)]
pub struct Machine {
    pub hash: String,
    pub path: PathBuf,
}

#[derive(Debug)]
pub struct Code {
    pub runtime: Runtime,
    pub checked: ember_wasm::Code,
    wasm: PathBuf,
    machines: Mutex<HashMap<String, Result<Machine, String>>>,
}

impl Code {
    pub fn open(runtime: Runtime, wasm: &Path, bytes: &[u8]) -> Result<Self, String> {
        let arch = std::env::consts::ARCH;
        let machine = compile(bytes, arch)?;
        let compiled = std::fs::read(&machine.path)
            .map_err(|error| format!("cannot read `{}`: {error}", machine.path.display()))?;
        let checked = runtime.load(&compiled, &machine.hash)?;
        Ok(Self {
            runtime,
            checked,
            wasm: wasm.to_path_buf(),
            machines: Mutex::new(HashMap::from([(arch.to_owned(), Ok(machine))])),
        })
    }

    pub fn machine(&self, arch: &str) -> Result<Machine, String> {
        let mut machines = self
            .machines
            .lock()
            .map_err(|_| "the module compiler failed".to_owned())?;
        machines
            .entry(arch.to_owned())
            .or_insert_with(|| {
                std::fs::read(&self.wasm)
                    .map_err(|error| format!("cannot read `{}`: {error}", self.wasm.display()))
                    .and_then(|bytes| compile(&bytes, arch))
            })
            .clone()
    }
}

fn compile(bytes: &[u8], arch: &str) -> Result<Machine, String> {
    let compiler = Compiler::for_arch(arch)?;
    let dir = ember_modules::cache("modules")?;
    let path = dir.join(format!(
        "{}-{arch}-{}.cwasm",
        ember_wasm::hash(bytes),
        compiler.fingerprint()
    ));
    if let Ok(cached) = std::fs::read(&path) {
        return Ok(Machine {
            hash: ember_wasm::hash(&cached),
            path,
        });
    }
    let compiled = compiler.precompile(bytes)?;
    store(&dir, &path, &compiled)?;
    Ok(Machine {
        hash: ember_wasm::hash(&compiled),
        path,
    })
}

fn store(dir: &Path, path: &Path, bytes: &[u8]) -> Result<(), String> {
    let failed = |error: std::io::Error| {
        format!(
            "cannot cache compiled module code in `{}`: {error}",
            dir.display()
        )
    };
    std::fs::create_dir_all(dir).map_err(failed)?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    let temporary = dir.join(format!(".{name}.{}", std::process::id()));
    std::fs::write(&temporary, bytes).map_err(failed)?;
    std::fs::rename(&temporary, path).map_err(failed)
}
