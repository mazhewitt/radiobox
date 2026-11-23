//! pi-deployment: the orchestrator container on the Pi starts `radiobox
//! server` with the rendered orchestrator.env as its whole environment. With
//! the Pi's picker values (RADIOBOX_SKILL_PICKER=1, KIND=hybrid, THRESHOLD=0.6,
//! RUST_LOG=info; the render is proven in
//! deploy/_lib/tests/test_pi_deployment_image_delivery_and_env_wiring.py) the
//! startup log must announce the picker.
//!
//! This runs the real binary, so it proves the line is emitted on the serve
//! path under the Pi's log level, not just that the string exists.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const PICKER_LINE: &str = "RADIOBOX_SKILL_PICKER=1 — unclaimed utterances routed via skill-picker";

// spec: pi-deployment/pi-boots-with-picker-enabled-in-hybrid-mode
#[test]
fn server_started_with_pi_picker_env_logs_picker_enabled_at_startup() {
    // A cwd with no .env, so dotenvy adds nothing to the container-like env.
    let cwd = tempfile::tempdir().expect("tempdir");
    let mut child = Command::new(env!("CARGO_BIN_EXE_radiobox"))
        .arg("server")
        .current_dir(cwd.path())
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", cwd.path())
        .env("RUST_LOG", "info")
        .env("RADIOBOX_SKILL_PICKER", "1")
        .env("RADIOBOX_SKILL_PICKER_KIND", "hybrid")
        .env("RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD", "0.6")
        .env("RADIOBOX_HTTP_LISTEN", "127.0.0.1:0")
        .env("RADIOBOX_RESOLVER_URL", "http://127.0.0.1:9")
        .env("RADIOBOX_ASR_URL", "http://127.0.0.1:9")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn radiobox server");

    let stderr = child.stderr.take().expect("stderr piped");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });

    // Poll the log against a bounded deadline; the machine may be loaded.
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut seen = Vec::new();
    let mut found = None;
    while found.is_none() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(left) {
            Ok(line) => {
                if line.contains(PICKER_LINE) {
                    found = Some(line.clone());
                }
                seen.push(line);
            }
            // stderr closed: the server exited without the line.
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();

    let line = found.unwrap_or_else(|| {
        panic!(
            "no `{PICKER_LINE}` line at startup; stderr was:\n{}",
            seen.join("\n")
        )
    });
    assert!(line.contains(" INFO "), "{line}");
    assert!(line.contains("kind=\"hybrid\""), "{line}");
    assert!(line.contains("threshold=0.6"), "{line}");
}
