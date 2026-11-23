//! speaker-zones: TTS stays in the kitchen while content is in the living room.
//!
//! Runs the real `radiobox-tts` binary in `pipewire` mode with stub `piper`
//! and `pw-play` executables on PATH, speaks a response, and checks the
//! stream it hands PipeWire: tagged `media.role=Notification` and naming no
//! sink of its own. The WirePlumber node rule shipped with the engine pins
//! exactly that role to `kitchen` and matches nothing else, so content
//! streams (untagged mpv/librespot) keep following the zone to the living
//! room. Zone state lives in the resolver; the TTS service never reads it.
//! The zone-switch half (content lands on living_room, the TTS stream is not
//! moved) is in resolver/tests/unit/speakerZonesVoiceFeedbackStaysKitchen.test.ts.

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

fn notification_pin_target(conf: &str) -> Vec<(String, String)> {
    // (matched media.role, target.node) for each node rule, comments stripped.
    let text: String = conf
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    let rules = &text[text.find("node.rules").expect("no node.rules block")..];
    let compact: String = rules.split_whitespace().collect();
    let mut found = Vec::new();
    let mut rest = compact.as_str();
    while let Some(i) = rest.find("matches=[") {
        rest = &rest[i + "matches=[".len()..];
        let end = rest.find(']').unwrap();
        let matcher = &rest[..end];
        let target = rest
            .find("target.node=\"")
            .map(|t| {
                let v = &rest[t + "target.node=\"".len()..];
                v[..v.find('"').unwrap()].to_string()
            })
            .unwrap_or_default();
        found.push((matcher.to_string(), target));
    }
    found
}

// spec: speaker-zones/tts-stays-in-the-kitchen-while-content-is-in-the-living-room
#[test]
fn tts_response_plays_as_a_kitchen_pinned_stream_and_content_is_not_matched() {
    let work: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "speaker-zones-tts-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&work);
    let bin = work.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let speech = work.join("speech.wav");
    write_wav(&speech);
    let model = work.join("model.onnx");
    std::fs::write(&model, b"").unwrap();
    let argv_log = work.join("pw-play.argv");
    write_stub(
        &bin,
        "piper",
        &format!("cat >/dev/null\ncp '{}' \"$4\"", speech.display()),
    );
    write_stub(
        &bin,
        "pw-play",
        &format!("for a in \"$@\"; do echo \"$a\"; done > '{}'", argv_log.display()),
    );

    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let _svc = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_radiobox-tts"))
            .env("PATH", path)
            .env("RADIOBOX_TTS_AUDIO_OUT", "pipewire")
            .env("PIPER_MODEL_PATH", &model)
            .env("RADIOBOX_TTS_LISTEN", format!("127.0.0.1:{port}"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let response = post_speak(port, Instant::now() + Duration::from_secs(90));
    assert!(response.starts_with("HTTP/1.1 200"), "speak failed: {response}");

    let argv: Vec<String> = std::fs::read_to_string(&argv_log)
        .expect("TTS never reached pw-play")
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(&argv[..2], ["--media-role", "Notification"], "argv: {argv:?}");
    assert!(
        !argv.iter().any(|a| a.starts_with("--target") || a == "-a"),
        "TTS must not pick a sink itself: {argv:?}"
    );

    let conf = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../pipewire/config/wireplumber/wireplumber.conf.d/10-radiobox.conf"),
    )
    .unwrap();
    let rules = notification_pin_target(&conf);
    // The only node rule pins Notification streams to the kitchen; nothing
    // else (content) is matched, so content keeps its living-room target.
    assert_eq!(
        rules,
        vec![("{media.role=\"Notification\"}".to_string(), "kitchen".to_string())]
    );

    let _ = std::fs::remove_dir_all(&work);
}
