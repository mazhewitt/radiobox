//! speech-understanding: the laptop CLI (`radiobox say` / `radiobox listen`)
//! against an unreachable orchestrator URL.

use std::net::TcpListener;
use std::process::{Command, Output};

/// Run the `radiobox` binary with the orchestrator URL set and no
/// backtrace env, so any backtrace in the output comes from the binary.
fn run_cli(orchestrator_url: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_radiobox"))
        .args(args)
        .env("RADIOBOX_ORCHESTRATOR_URL", orchestrator_url)
        .env_remove("RUST_BACKTRACE")
        .env_remove("RUST_LIB_BACKTRACE")
        .output()
        .expect("failed to run radiobox binary")
}

// spec: speech-understanding/orchestrator-unreachable-from-the-laptop
#[test]
fn cli_say_and_listen_exit_non_zero_naming_the_unreachable_url() {
    let addr = {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.local_addr().expect("addr")
    };
    let url = format!("http://{addr}");

    let wav_dir = tempfile::tempdir().expect("tempdir");
    let wav = wav_dir.path().join("utterance.wav");
    std::fs::write(&wav, b"RIFF0000WAVE").expect("write wav");

    for args in [
        vec!["say", "play Radio 4"],
        vec!["listen", wav.to_str().expect("utf8 path")],
    ] {
        let output = run_cli(&url, &args);
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        assert!(!output.status.success(), "{args:?} exited zero");
        assert_eq!(output.status.code(), Some(1), "{args:?}: {stderr}");
        assert!(
            stderr.contains(&format!("orchestrator unreachable at {url}")),
            "{args:?}: {stderr}"
        );
        assert!(stderr.contains("set RADIOBOX_ORCHESTRATOR_URL"), "{args:?}: {stderr}");
        assert!(
            stderr.contains("start the orchestrator container"),
            "{args:?}: {stderr}"
        );
        assert!(!stderr.contains("panicked"), "{args:?}: {stderr}");
        assert!(!stderr.to_lowercase().contains("backtrace"), "{args:?}: {stderr}");
    }
}
