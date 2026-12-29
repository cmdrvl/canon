use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Child, Command, Output},
    time::{Duration, Instant},
};

struct Twin(Child);

impl Twin {
    fn start(command: &mut Command) -> std::io::Result<Self> {
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(command, 0);
        command
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map(Self)
    }

    fn wait(mut self, timeout: Duration) -> Option<Output> {
        let start = Instant::now();
        while start.elapsed() < timeout {
            if self.0.try_wait().unwrap().is_some() {
                let mut output = Output {
                    status: self.0.wait().unwrap(),
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                };
                use std::io::Read;
                self.0
                    .stdout
                    .take()
                    .unwrap()
                    .read_to_end(&mut output.stdout)
                    .unwrap();
                self.0
                    .stderr
                    .take()
                    .unwrap()
                    .read_to_end(&mut output.stderr)
                    .unwrap();
                return Some(output);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }
}

impl Drop for Twin {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_some() {
            return;
        }
        #[cfg(unix)]
        let _ = Command::new("/bin/kill")
            .args(["-KILL", "--", &format!("-{}", self.0.id())])
            .output();
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(unix)]
#[allow(dead_code)]
pub fn exercise_teardown(root: &Path) {
    let binary = std::env::var_os("TWINNING_BIN").unwrap();
    let spawn = |label: &str| {
        let mut cmd = Command::new(&binary);
        cmd.env_clear()
            .env("HOME", root)
            .env("PATH", "/usr/bin:/bin")
            .current_dir(root)
            .args([
                "rest",
                "--host",
                "127.0.0.1",
                "--port",
                "0",
                "--spec",
                "spec.json",
                "--run",
                &format!(r#"echo "$TWIN_BASE_URL" > {label}; exec sleep 30"#),
            ]);
        let twin = Twin::start(&mut cmd).unwrap();
        let start = Instant::now();
        while !root.join(label).exists() {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(10));
        }
        let address = fs::read_to_string(root.join(label)).unwrap();
        let address = address
            .trim()
            .strip_prefix("http://127.0.0.1:")
            .unwrap()
            .parse::<u16>()
            .unwrap();
        assert!(std::net::TcpStream::connect(("127.0.0.1", address)).is_ok());
        (twin, address)
    };
    for label in ["cancel", "timeout", "panic"] {
        let (twin, port) = spawn(label);
        match label {
            "cancel" => drop(twin),
            "timeout" => assert!(twin.wait(Duration::from_millis(10)).is_none()),
            _ => assert!(
                std::panic::catch_unwind(move || {
                    let _guard = twin;
                    panic!("exercise listener teardown")
                })
                .is_err()
            ),
        }
        assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
    }
    assert!(Twin::start(&mut Command::new(root.join("missing-executable"))).is_err());
    println!("listener teardown verified after cancellation, timeout and unwinding");
}

/// Twinning assigns the port before starting the client and tears down the
/// listener before the caller replays the retained bytes.
#[allow(dead_code)]
pub fn rest(root: &Path, spec: &Value, child: &str, extra: &[&str]) -> Value {
    run(
        root,
        spec,
        child,
        &["rest", "--json", "--spec", "spec.json"],
        extra,
    )
}

#[allow(dead_code)]
pub fn mcp(root: &Path, spec: &Value, child: &str) -> Value {
    run(
        root,
        spec,
        child,
        &["mcp", "--manifest", "spec.json", "--auth-mode", "bypass"],
        &[],
    )
}

fn run(root: &Path, spec: &Value, child: &str, mode: &[&str], extra: &[&str]) -> Value {
    fs::write(root.join("spec.json"), serde_json::to_vec(spec).unwrap()).unwrap();
    let binary = std::env::var_os("TWINNING_BIN").expect("provide the pinned Twinning executable");
    let version = Command::new(&binary)
        .env_clear()
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        "twinning 0.11.3"
    );
    let mut command = Command::new(binary);
    command
        .current_dir(root)
        .env_clear()
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .args(mode)
        .args([
            "--host",
            "127.0.0.1",
            "--port",
            "0",
            "--report",
            "twin.json",
        ])
        .args(extra)
        .args(["--run", child]);
    let run = Twin::start(&mut command)
        .unwrap()
        .wait(Duration::from_secs(60))
        .expect("Twinning timeout");
    assert!(
        run.status.success(),
        "{} {} {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr),
        fs::read_to_string(root.join("log"))
            .unwrap_or_else(|_| fs::read_to_string(root.join("result.json")).unwrap_or_default())
    );
    let report: Value = serde_json::from_slice(&fs::read(root.join("twin.json")).unwrap()).unwrap();
    assert!(report["session"]["request_count"].is_number());
    let session = &report["session"];
    if mode[0] == "rest" {
        let count = session["response_stubs"]
            .as_object()
            .map_or(0, |stubs| stubs.values().map(|v| v.as_u64().unwrap()).sum());
        assert_eq!(
            session["request_count"], count,
            "unmatched REST request: {session}"
        );
        assert_eq!(report["policy_signals"]["refusal_count"], 0);
        assert_eq!(report["policy_signals"]["constraint_violation_count"], 0);
    }
    println!(
        "{} calls={} matched={} listener stopped",
        mode[0], session["request_count"], session["response_stubs"]
    );
    report
}
