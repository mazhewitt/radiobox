//! tts-packaging: a missing Piper model fails the service fast.
//!
//! Runs the real `radiobox-tts` binary with `PIPER_MODEL_PATH` pointing at a
//! file that does not exist and checks it exits non-zero, before serving,
//! with a clear missing-model error on stderr. Under the Quadlet unit the
//! container's stderr is what `journalctl -u radiobox-piper.service` shows,
//! so the test also pins that the shipped unit does not divert container
//! logs away from the journal (no `LogDriver=` override).

use std::io::Read;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

// spec: tts-packaging/missing-model-fails-fast
#[test]
fn missing_model_exits_non_zero_with_clear_error_before_serving() {
    let dir = std::env::temp_dir().join(format!("tts-missing-model-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let missing = dir.join("no-such-voice.onnx");
    assert!(!missing.exists());

    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();

    let mut child = Command::new(env!("CARGO_BIN_EXE_radiobox-tts"))
        .env("PIPER_MODEL_PATH", &missing)
        .env("RADIOBOX_TTS_LISTEN", format!("127.0.0.1:{port}"))
        .env("RADIOBOX_TTS_AUDIO_OUT", "null")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("radiobox-tts kept running with a missing model");
        }
        std::thread::park_timeout(Duration::from_millis(50));
    };

    let mut stderr = String::new();
    child.stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    let mut stdout = String::new();
    child.stdout.take().unwrap().read_to_string(&mut stdout).unwrap();

    assert!(!status.success(), "expected non-zero exit, got {status:?}");
    assert!(
        stderr.contains(&format!("Piper model not found at {}", missing.display())),
        "stderr lacks a clear missing-model error: {stderr:?}"
    );
    assert!(!stdout.contains("listening"), "service started serving: {stdout:?}");

    let unit = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../deploy/ansible/roles/quadlet_install/templates/radiobox-piper.container.j2"),
    )
    .unwrap();
    assert!(
        !unit.lines().any(|l| l.trim_start().starts_with("LogDriver=")),
        "radiobox-piper unit diverts container stderr away from the journal"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
