use serde_json::Value;
use std::{fs, path::Path, process::Command};

/// Twinning assigns the port before starting the client and tears down the
/// listener before the caller replays the retained bytes.
pub fn rest(root: &Path, spec: &Value, child: &str, extra: &[&str]) -> Value {
    fs::write(root.join("spec.json"), serde_json::to_vec(spec).unwrap()).unwrap();
    let binary = std::env::var_os("TWINNING_BIN").expect("provide the pinned Twinning executable");
    let run = Command::new(binary)
        .current_dir(root)
        .env_clear()
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .args([
            "rest",
            "--json",
            "--host",
            "127.0.0.1",
            "--port",
            "0",
            "--spec",
            "spec.json",
            "--report",
            "twin.json",
        ])
        .args(extra)
        .args(["--run", child])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{} {} {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr),
        fs::read_to_string(root.join("result.json")).unwrap_or_default()
    );
    let report: Value = serde_json::from_slice(&fs::read(root.join("twin.json")).unwrap()).unwrap();
    assert!(report["session"]["request_count"].is_number());
    report
}
