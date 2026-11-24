//! tts-packaging: the RADIOBOX_TTS_OUTPUT_DEVICE override reaches aplay.
//!
//! Runs the real `radiobox-tts` binary in `alsa` mode with the override set
//! in its environment (as `/etc/radiobox/piper.env` provides it), with stub
//! `piper` and `aplay` executables on PATH, and speaks a request. The first
//! test checks aplay is pointed at the override device with `-D`; the second
//! makes aplay fail as an absent device does and checks the 5xx body names
//! the device.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const OVERRIDE: &str = "hw:CARD=C50,DEV=0";

struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn write_wav(path: &Path) {
    let rate: u32 = 16_000;
    let pcm = vec![0u8; 3_200];
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    b.extend_from_slice(&pcm);
    std::fs::write(path, b).unwrap();
}

fn write_stub(dir: &Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn post_speak(port: u16, deadline: Instant) -> String {
    let body = r#"{"text":"the kitchen timer is set"}"#;
    loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(mut s) => {
                s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
                write!(
                    s,
                    "POST /speak HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
                let mut out = String::new();
                s.read_to_string(&mut out).unwrap();
                return out;
            }
            Err(e) => {
                assert!(Instant::now() < deadline, "tts service never listened: {e}");
                std::thread::park_timeout(Duration::from_millis(50));
            }
        }
    }
}

/// Starts the alsa-mode service with the override set and `aplay_body` as
/// the aplay stub, speaks once, and returns (HTTP response, aplay argv log).
fn speak_with_override(tag: &str, aplay_body: &str) -> (String, PathBuf, PathBuf) {
    let work: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "tts-output-device-{}-{}",
        tag,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&work);
    let bin = work.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let speech = work.join("speech.wav");
    write_wav(&speech);
    let model = work.join("model.onnx");
    std::fs::write(&model, b"").unwrap();
    let argv_log = work.join("aplay.argv");
    write_stub(
        &bin,
        "piper",
        &format!("cat >/dev/null\ncp '{}' \"$4\"", speech.display()),
    );
    write_stub(
        &bin,
        "aplay",
        &format!(
            "for a in \"$@\"; do echo \"$a\"; done > '{}'\n{}",
            argv_log.display(),
            aplay_body
        ),
    );

    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let _svc = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_radiobox-tts"))
            .env("PATH", path)
            .env("RADIOBOX_TTS_AUDIO_OUT", "alsa")
            .env("RADIOBOX_TTS_OUTPUT_DEVICE", OVERRIDE)
            .env("PIPER_MODEL_PATH", &model)
            .env("RADIOBOX_TTS_LISTEN", format!("127.0.0.1:{port}"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let response = post_speak(port, Instant::now() + Duration::from_secs(90));
    (response, argv_log, work)
}

// spec: tts-packaging/output-device-override-is-honored
#[test]
fn output_device_override_is_passed_to_aplay_as_the_playback_device() {
    let (response, argv_log, work) = speak_with_override("ok", "exit 0");
    assert!(response.starts_with("HTTP/1.1 200"), "speak failed: {response}");

    let argv: Vec<String> = std::fs::read_to_string(&argv_log)
        .expect("TTS never reached aplay")
        .lines()
        .map(str::to_string)
        .collect();
    let d = argv
        .iter()
        .position(|a| a == "-D")
        .unwrap_or_else(|| panic!("aplay got no -D device (baked default used): {argv:?}"));
    assert_eq!(argv.get(d + 1).map(String::as_str), Some(OVERRIDE), "argv: {argv:?}");
    assert_eq!(argv.iter().filter(|a| *a == "-D").count(), 1, "argv: {argv:?}");

    let _ = std::fs::remove_dir_all(&work);
}

// spec: tts-packaging/output-device-override-is-honored
#[test]
fn unavailable_output_device_returns_5xx_naming_the_device() {
    let (response, argv_log, work) = speak_with_override(
        "missing",
        "echo \"aplay: main:831: audio open error: No such device\" >&2\nexit 1",
    );
    let status: u16 = response
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("no status line: {response}"));
    assert!((500..600).contains(&status), "expected 5xx, got: {response}");
    assert!(std::fs::read_to_string(&argv_log).is_ok(), "TTS never reached aplay");

    let body = &response[response.find("\r\n\r\n").expect("no body") + 4..];
    assert!(
        body.contains(&format!("'{OVERRIDE}'")),
        "error body must name the device: {body}"
    );

    let _ = std::fs::remove_dir_all(&work);
}
