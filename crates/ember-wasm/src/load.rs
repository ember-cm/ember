use sha2::{Digest, Sha256};
use wasmtime::component::Component;

use crate::{Code, Runtime};

pub fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

impl Runtime {
    pub fn load(&self, bytes: &[u8], sha256: &str) -> Result<Code, String> {
        let found = hash(bytes);
        if found != sha256 {
            return Err(format!(
                "the module code has hash {found}, not {sha256}; it is not loaded"
            ));
        }
        #[allow(unsafe_code)]
        // SAFETY: the bytes were made by `Runtime::precompile` of the same Ember build on the
        // controller, and the hash above proves they are exactly the bytes the controller sent.
        let component = unsafe { Component::deserialize(&self.engine, bytes) };
        component
            .map(|component| Code { component })
            .map_err(|error| format!("cannot load the module code: {error:#}"))
    }
}
