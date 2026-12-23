use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

pub fn probe() -> &'static [u8] {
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
