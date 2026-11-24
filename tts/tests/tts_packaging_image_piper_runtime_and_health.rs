//! tts-packaging: the Piper image contains the Piper runtime and the pinned
//! voice model, and `GET /health` reports the selected voice and model path.
//!
//! Offline proof, without building the image: the Ansible image-delivery
//! task builds `tts/Containerfile`; the runtime stage puts `piper` on PATH
//! and runs it at build time (`piper --help`), downloads the model to the
//! exact file `ENV PIPER_MODEL_PATH` names and fails the build unless it is
//! non-empty (`test -s`). The real `radiobox-tts` binary is then started
//! with the image's `PIPER_VOICE` and a model path and asked for `/health`.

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

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn containerfile() -> String {
    std::fs::read_to_string(repo_root().join("tts/Containerfile")).unwrap()
}

/// `ENV NAME=value` from the final (runtime) stage.
fn runtime_env(cf: &str, name: &str) -> String {
    let runtime = &cf[cf.rfind("\nFROM ").expect("no runtime stage")..];
    let prefix = format!("ENV {name}=");
    runtime
        .lines()
        .find_map(|l| l.trim().strip_prefix(prefix.as_str()).map(|v| v.trim().to_string()))
        .unwrap_or_else(|| panic!("runtime stage sets no {name}"))
}

/// The `RUN` instructions of the runtime stage, continuation lines joined.
fn runtime_runs(cf: &str) -> Vec<String> {
    let runtime = &cf[cf.rfind("\nFROM ").expect("no runtime stage")..];
    let mut runs = Vec::new();
    let mut cur: Option<String> = None;
    for line in runtime.lines() {
        let t = line.trim();
        if let Some(c) = cur.as_mut() {
            c.push(' ');
            c.push_str(t.trim_end_matches('\\'));
            if !t.ends_with('\\') {
                runs.push(cur.take().unwrap());
            }
        } else if let Some(rest) = t.strip_prefix("RUN ") {
            if t.ends_with('\\') {
                cur = Some(rest.trim_end_matches('\\').to_string());
            } else {
                runs.push(rest.to_string());
            }
        }
    }
    runs
}

// spec: tts-packaging/image-contains-piper-runtime-and-voice-model
#[test]
fn image_delivery_builds_piper_image_with_runnable_piper_and_pinned_model_at_model_path() {
    // WHEN the Ansible image-delivery tasks build the Piper image ...
    let tasks = std::fs::read_to_string(
        repo_root().join("deploy/ansible/roles/image_delivery/tasks/main.yml"),
    )
    .unwrap();
    let build = &tasks[tasks.find("- name: Build Piper image").expect("no Piper build task")..];
    let build = &build[..build[1..].find("\n- name:").map(|i| i + 1).unwrap_or(build.len())];
    assert!(build.contains("podman build"), "Piper build task does not run podman build");
    assert!(build.contains("-f tts/Containerfile"), "Piper image not built from tts/Containerfile");

    let cf = containerfile();
    // THEN the image contains a runnable Piper binary: copied into the
    // runtime stage, on PATH, and executed during the build.
    assert!(
        cf.contains("COPY --from=builder /build/piper /opt/piper"),
        "runtime stage does not carry the Piper runtime"
    );
    assert!(
        cf.contains("ln -s /opt/piper/piper /usr/local/bin/piper"),
        "piper is not put on PATH"
    );
    assert_eq!(runtime_env(&cf, "LD_LIBRARY_PATH"), "/opt/piper");
    let runs = runtime_runs(&cf);
    let model_path = runtime_env(&cf, "PIPER_MODEL_PATH");
    let fetch = runs
        .iter()
        .find(|r| r.contains(&format!("-o {model_path} ")))
        .unwrap_or_else(|| panic!("no RUN downloads the model to {model_path}"));
    assert!(fetch.contains("piper --help"), "piper is never run in the built image");

    // AND the configured default model exists at ${PIPER_MODEL_PATH}: the
    // build fails unless the downloaded file is non-empty.
    assert!(
        fetch.contains(&format!("test -s {model_path} ")),
        "build does not assert the model at {model_path} is non-empty"
    );
    assert!(fetch.contains("curl -fL"), "model download does not fail on HTTP error");
    let voice = runtime_env(&cf, "PIPER_VOICE");
    assert_eq!(model_path, format!("/piper/{voice}.onnx"), "model path and voice disagree");
}

fn get_health(port: u16, deadline: Instant) -> String {
    loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(mut s) => {
                s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
                write!(s, "GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").unwrap();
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

// spec: tts-packaging/image-contains-piper-runtime-and-voice-model
#[test]
fn health_reports_the_image_voice_and_model_path() {
    let cf = containerfile();
    let voice = runtime_env(&cf, "PIPER_VOICE");
    let work = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("tts-packaging-health-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).unwrap();
    let model = work.join(format!("{voice}.onnx"));
    std::fs::write(&model, b"model").unwrap();

    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let _svc = KillOnDrop(
        Command::new(env!("CARGO_BIN_EXE_radiobox-tts"))
            .env("RADIOBOX_TTS_AUDIO_OUT", "null")
            .env("PIPER_MODEL_PATH", &model)
            .env("PIPER_VOICE", &voice)
            .env("RADIOBOX_TTS_LISTEN", format!("127.0.0.1:{port}"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let resp = get_health(port, Instant::now() + Duration::from_secs(30));
    assert!(resp.starts_with("HTTP/1.1 200"), "health not 200: {resp}");
    let body = &resp[resp.find("\r\n\r\n").unwrap() + 4..];
    let body = &body[body.find('{').expect("no JSON body")..=body.rfind('}').unwrap()];
    let json: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(json["voice"], voice.as_str());
    assert_eq!(json["model_path"], model.to_str().unwrap());
    assert_eq!(json["ready"], true);
}
