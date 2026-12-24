//! Write Ember modules in Rust.
//!
//! A package implements [`Package`] and exports it with [`package!`].

#[doc(hidden)]
#[allow(unsafe_code)]
pub mod bindings {
    wit_bindgen::generate!({
        path: "../../crates/ember-wasm/wit",
        world: "module",
        pub_export_macro: true,
        default_bindings_module: "ember_module::bindings",
    });
}

mod de;
mod host;
mod outcome;
mod value;

pub use de::from_value;
pub use host::{
    Connection, FileInfo, FileKind, Output, Response, api, connect, kept, read, remove, run, stat,
    write,
};
pub use outcome::{Effect, Outcome, Problem, Text};
pub use value::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Failed(String),
    Unknown(String),
}

impl Error {
    pub fn failed(message: impl Into<String>) -> Self {
        Self::Failed(message.into())
    }

    pub fn unknown(reason: impl Into<String>) -> Self {
        Self::Unknown(reason.into())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Failed(message) | Self::Unknown(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

pub trait Package {
    fn validate(_module: &str, _args: &Value) -> Vec<Problem> {
        Vec::new()
    }

    fn run(module: &str, args: &Value, check: bool) -> Result<Outcome>;
}

#[doc(hidden)]
pub mod adapter {
    use crate::bindings::{Outcome as RawOutcome, Problem as RawProblem, Value as RawValue};
    use crate::{Error, Outcome, Package, Text, Value};

    pub fn validate<P: Package>(module: &str, args: &RawValue) -> Vec<RawProblem> {
        match Value::from_atoms(args) {
            Ok(args) => P::validate(module, &args)
                .into_iter()
                .map(crate::Problem::into_raw)
                .collect(),
            Err(message) => vec![RawProblem {
                field: String::new(),
                message,
                hint: None,
            }],
        }
    }

    pub fn run<P: Package>(
        module: &str,
        args: &RawValue,
        check: bool,
    ) -> Result<RawOutcome, String> {
        let args = Value::from_atoms(args)?;
        match P::run(module, &args, check) {
            Ok(outcome) => Ok(outcome.into_raw()),
            Err(Error::Unknown(reason)) => {
                Ok(Outcome::unknown(Text::new().plain(reason)).into_raw())
            }
            Err(Error::Failed(message)) => Err(message),
        }
    }
}

#[macro_export]
macro_rules! package {
    ($package:ty) => {
        struct EmberGuest;

        impl $crate::bindings::Guest for EmberGuest {
            fn validate(
                module: String,
                args: $crate::bindings::Value,
            ) -> Vec<$crate::bindings::Problem> {
                $crate::adapter::validate::<$package>(&module, &args)
            }

            fn run(
                module: String,
                args: $crate::bindings::Value,
                check: bool,
            ) -> ::std::result::Result<$crate::bindings::Outcome, ::std::string::String> {
                $crate::adapter::run::<$package>(&module, &args, check)
            }
        }

        $crate::bindings::export!(EmberGuest with_types_in $crate::bindings);
    };
}
