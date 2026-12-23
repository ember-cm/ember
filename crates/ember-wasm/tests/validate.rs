#![cfg(test)]

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use ember_protocol::Data;
use ember_wasm::{Problem, Runtime};

fn probe() -> &'static [u8] {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    WASM.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let target = root.join("../../target/probe");
        let status = Command::new(env!("CARGO"))
            .args([
                "build",
                "--quiet",
                "--release",
                "--target",
                "wasm32-wasip2",
                "--manifest-path",
            ])
            .arg(root.join("tests/probe/Cargo.toml"))
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .unwrap();
        assert!(
            status.success(),
            "building the probe module failed; is the wasm32-wasip2 target installed?"
        );
        std::fs::read(target.join("wasm32-wasip2/release/probe.wasm")).unwrap()
    })
}

fn args(keys: &[&str]) -> Data {
    Data::Map(
        keys.iter()
            .map(|key| ((*key).to_owned(), Data::Bool(true)))
            .collect(),
    )
}

#[test]
fn validate_passes_arguments_and_returns_problems() {
    let runtime = Runtime::new().unwrap();
    let code = runtime.compile(probe()).unwrap();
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
    let code = runtime.compile(probe()).unwrap();
    let problems = runtime.validate(&code, "reach", args(&[])).unwrap();
    assert_eq!(
        problems[0].message,
        "`read-file` is not available while checking arguments"
    );
}

#[test]
fn validate_stops_a_module_that_never_returns() {
    let runtime = Runtime::new().unwrap();
    let code = runtime.compile(probe()).unwrap();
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
    let runtime = Runtime::new().unwrap();
    let error = runtime.compile(b"\0asm not really").unwrap_err();
    assert!(error.starts_with("is not a valid module"), "{error}");
}
