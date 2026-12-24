#![cfg(test)]

mod common;

use std::time::{Duration, Instant};

use common::probe;
use ember_protocol::Data;
use ember_wasm::{Code, Compiler, Problem, Runtime, hash};

fn args(keys: &[&str]) -> Data {
    Data::Map(
        keys.iter()
            .map(|key| ((*key).to_owned(), Data::Bool(true)))
            .collect(),
    )
}

fn load(runtime: &Runtime) -> Code {
    let compiled = Compiler::for_arch(std::env::consts::ARCH)
        .unwrap()
        .precompile(probe())
        .unwrap();
    runtime.load(&compiled, &hash(&compiled)).unwrap()
}

#[test]
fn validate_passes_arguments_and_returns_problems() {
    let runtime = Runtime::new().unwrap();
    let code = load(&runtime);
    assert_eq!(
        runtime.validate(&code, "echo", args(&["name"])).unwrap(),
        Vec::new()
    );
    assert_eq!(
        runtime
            .validate(&code, "echo", args(&["name", "fail"]))
            .unwrap(),
        vec![Problem {
            field: "fail".to_owned(),
            message: "`fail` is set".to_owned(),
            hint: Some("remove it".to_owned()),
        }]
    );
}

#[test]
fn validate_has_no_capabilities() {
    let runtime = Runtime::new().unwrap();
    let code = load(&runtime);
    let problems = runtime.validate(&code, "reach", args(&[])).unwrap();
    assert_eq!(
        problems[0].message,
        "`read-file` is not available while checking arguments"
    );
}

#[test]
fn validate_stops_a_module_that_never_returns() {
    let runtime = Runtime::new().unwrap();
    let code = load(&runtime);
    let started = Instant::now();
    let error = runtime.validate(&code, "spin", args(&[])).unwrap_err();
    assert!(
        error.starts_with("the module failed while checking arguments"),
        "{error}"
    );
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[test]
fn invalid_code_is_refused() {
    let compiler = Compiler::for_arch(std::env::consts::ARCH).unwrap();
    let error = compiler.precompile(b"\0asm not really").unwrap_err();
    assert!(error.starts_with("is not a valid module"), "{error}");
}
