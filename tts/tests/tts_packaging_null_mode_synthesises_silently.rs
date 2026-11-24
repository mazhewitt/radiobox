//! tts-packaging: with `RADIOBOX_TTS_AUDIO_OUT=null` (what a guest without
//! `/dev/snd/controlC0` and with PipeWire off is rendered) synthesis can
//! still be smoke-tested without audible output.
//!
//! Runs the real `radiobox-tts` binary in `null` mode with stub `piper`,
//! `aplay` and `pw-play` executables on PATH and speaks once. The stub piper
//! records that it was asked to synthesise; the players record any call. The
//! request must succeed, piper must have run, and no player may have been
//! started. The env-file half is proven by
//! deploy/_lib/tests/test_tts_packaging_null_audio_out_without_alsa.py.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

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
    let body = r#"{"text":"smoke test, no speaker attached"}"#;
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

// spec: tts-packaging/non-alsa-guest-configures-null-audio-output
#[test]
fn null_mode_speak_synthesises_and_plays_nothing() {
    let work: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("tts-null-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let bin = work.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let speech = work.join("speech.wav");
    write_wav(&speech);
    let model = work.join("model.onnx");
    std::fs::write(&model, b"").unwrap();
    let synth_log = work.join("piper.ran");
    let play_log = work.join("player.ran");
    write_stub(
        &bin,
        "piper",
        &format!(
            "cat > '{}'\ncp '{}' \"$4\"",
            synth_log.display(),
            speech.display()
        ),
    );
    for player in ["aplay", "pw-play"] {
        write_stub(&bin, player, &format!("echo {player} >> '{}'", play_log.display()));
    }

    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let _svc = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_radiobox-tts"))
            .env("PATH", path)
            .env("RADIOBOX_TTS_AUDIO_OUT", "null")
            .env("PIPER_MODEL_PATH", &model)
            .env("RADIOBOX_TTS_LISTEN", format!("127.0.0.1:{port}"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let response = post_speak(port, Instant::now() + Duration::from_secs(90));
    assert!(response.starts_with("HTTP/1.1 200"), "smoke speak failed: {response}");
    assert!(response.contains(r#""audio_out":"null""#), "response: {response}");
    let fed = std::fs::read_to_string(&synth_log).expect("piper was never asked to synthesise");
    assert!(fed.contains("smoke test, no speaker attached"), "piper stdin: {fed:?}");
    assert!(
        !play_log.exists(),
        "null mode started a player: {:?}",
        std::fs::read_to_string(&play_log).unwrap_or_default()
    );

    let _ = std::fs::remove_dir_all(&work);
}
