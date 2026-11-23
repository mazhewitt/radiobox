//! activations-buffer: the `RADIOBOX_ACTIVATIONS_*` startup env vars. Each
//! test reads the env through `Config::from_env` and builds the real
//! `ServerState`. The default and opt-out tests drive `POST /listen` through
//! the real router (a stub gRPC ASR answers one success and one failing
//! turn); the cap test drives `record` on the server's writer directly.
//!
//! Own binary: the tests mutate process env (serialised by `ENV_LOCK`) and
//! install a process-global capturing subscriber for the startup log line.

mod http_common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use http_common::multipart_listen_request;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::activations::{
    ActivationConfig, ActivationEvent, ActivationWriter, IntentInfo, IntentVia, Outcome,
};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;
use uuid::Uuid;

const ACTIVATION_VARS: [&str; 4] = [
    "RADIOBOX_ACTIVATIONS_ENABLED",
    "RADIOBOX_ACTIVATIONS_DIR",
    "RADIOBOX_ACTIVATIONS_CAP",
    "RADIOBOX_ACTIVATIONS_MAX_WAV_BYTES",
];

/// Request audio the stub ASR transcribes as a timer command (a regex
/// fast-path success turn that needs no resolver or LLM).
const OK_WAV: &str = "RIFFfakeWAVE-ok-turn";
/// Request audio the stub ASR fails on (ASR-unavailable error turn).
const FAIL_WAV: &str = "RIFFfakeWAVE-asr-fails";

struct StubAsr;

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        if req.get_ref().audio_wav == FAIL_WAV.as_bytes() {
            return Err(Status::unavailable("stub asr down"));
        }
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: "set a five minute timer".to_string(),
            dur_ms: 42,
            model_id: "stub-whisper".to_string(),
        }))
    }
}

async fn spawn_asr_stub() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr");
    let addr = listener.local_addr().expect("asr addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr))
            .serve_with_incoming(incoming)
            .await
            .expect("asr serve");
    });
    format!("http://{addr}")
}

/// POST one `/listen` turn carrying `wav` under the given turn id; return
/// the HTTP status.
async fn post_listen(state: &Arc<ServerState>, turn_id: Uuid, wav: &str) -> StatusCode {
    let mut request =
        multipart_listen_request("rb-activations-env", wav, Some("wakeword"), None, None, None);
    request.headers_mut().insert(
        radiobox_common::TURN_ID_HEADER,
        turn_id.to_string().parse().expect("header value"),
    );
    router(state.clone())
        .oneshot(request)
        .await
        .expect("listen response")
        .status()
}

static ENV_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

impl Capture {
    fn take(&self) -> String {
        let mut buf = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let text = String::from_utf8_lossy(&buf).into_owned();
        buf.clear();
        text
    }
}

fn capture() -> &'static Capture {
    static CAPTURE: OnceLock<Capture> = OnceLock::new();
    CAPTURE.get_or_init(|| {
        let cap = Capture::default();
        tracing_subscriber::fmt()
            .with_writer(cap.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::INFO)
            .init();
        cap
    })
}

/// Clears every activations var, then sets `vars`. Restored on drop.
struct ActivationEnv;

impl ActivationEnv {
    fn set(vars: &[(&str, &str)]) -> Self {
        Self::set_with_asr("http://127.0.0.1:1", vars)
    }

    /// Non-activation vars only: the ASR endpoint (mandatory for
    /// `Config::from_env`), dry-run so no real playback is attempted, and a
    /// dead Ollama so no turn can reach a live model.
    fn set_with_asr(asr_url: &str, vars: &[(&str, &str)]) -> Self {
        for k in ACTIVATION_VARS {
            std::env::remove_var(k);
        }
        std::env::set_var("RADIOBOX_ASR_URL", asr_url);
        std::env::set_var("RADIOBOX_DRY_RUN", "true");
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
        for (k, v) in vars {
            std::env::set_var(k, v);
        }
        ActivationEnv
    }
}

impl Drop for ActivationEnv {
    fn drop(&mut self) {
        for k in ACTIVATION_VARS {
            std::env::remove_var(k);
        }
    }
}

fn event(idx: u64) -> ActivationEvent {
    ActivationEvent {
        turn_id: Uuid::new_v4(),
        recorded_at: DateTime::<Utc>::from_timestamp_millis(1_700_000_000_000 + idx as i64 * 1000)
            .expect("valid timestamp"),
        wake_confidence: None,
        wav: vec![idx as u8; 8],
        asr: None,
        intent: IntentInfo {
            skill: None,
            via: IntentVia::None,
            command: None,
            args: None,
        },
        outcome: Outcome::Success,
        total_ms: 1,
        error: None,
        route_path: radiobox_orchestrator::skills::RoutePath::Claimed,
        picker_pick: None,
        picker_invalid_response: false,
        picker_kind: None,
        current_provider: radiobox_orchestrator::spotify::Provider::Bbc,
    }
}

fn stem_of(e: &ActivationEvent) -> String {
    format!(
        "{}_{}",
        e.recorded_at.format("%Y-%m-%dT%H-%M-%S-%3fZ"),
        &e.turn_id.simple().to_string()[..8]
    )
}

/// stem -> set of extensions present (tmp files ignored).
fn files_by_stem(dir: &Path) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd {
        let name = e.expect("entry").file_name().into_string().unwrap();
        if name.ends_with(".tmp") {
            continue;
        }
        if let Some((stem, ext)) = name.rsplit_once('.') {
            out.entry(stem.to_string()).or_default().insert(ext.to_string());
        }
    }
    out
}

/// Every file under `dir`, recursively (including `.tmp`).
fn all_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd {
        let p = e.expect("entry").path();
        if p.is_dir() {
            out.extend(all_files(&p));
        } else {
            out.push(p);
        }
    }
    out
}

async fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn record_and_wait(writer: &ActivationWriter, dir: &Path, ev: ActivationEvent) {
    let stem = stem_of(&ev);
    writer.record(ev);
    wait_until(&format!("stem {stem}"), || {
        files_by_stem(dir).get(&stem).is_some_and(|x| x.len() == 2)
    })
    .await;
}

// spec: activations-buffer/enabled-by-default
#[tokio::test]
async fn activations_enabled_by_default_under_default_dir_and_record_every_listen() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let asr_url = spawn_asr_stub().await;
    let _env = ActivationEnv::set_with_asr(&asr_url, &[]);

    let cfg = Config::from_env().expect("config");
    assert!(cfg.activations_enabled, "ENABLED defaults to true");
    assert_eq!(
        cfg.activations_dir,
        PathBuf::from("/var/lib/radiobox/activations"),
        "default directory"
    );

    // The default dir is not writable offline: point the same defaulted
    // config at a temp dir and drive real /listen turns through the router.
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = cfg;
    cfg.activations_dir = tmp.path().to_path_buf();
    let state = ServerState::new(cfg).expect("server state");

    let turns = [
        (OK_WAV, "success", true),
        (FAIL_WAV, "error", false),
        (OK_WAV, "success", true),
    ];
    let mut stems = Vec::new();
    for (i, (wav, outcome, ok)) in turns.into_iter().enumerate() {
        let turn_id = Uuid::new_v4();
        let status = post_listen(&state, turn_id, wav).await;
        assert_eq!(status.is_success(), ok, "turn {i} status {status}");

        let suffix = format!("_{}", &turn_id.simple().to_string()[..8]);
        wait_until(&format!("record for turn {i}"), || {
            files_by_stem(tmp.path())
                .iter()
                .any(|(stem, exts)| stem.ends_with(&suffix) && exts.len() == 2)
        })
        .await;
        let files = files_by_stem(tmp.path());
        assert_eq!(files.len(), i + 1, "one stem per /listen: {files:?}");
        let stem = files
            .keys()
            .find(|stem| stem.ends_with(&suffix))
            .expect("stem")
            .clone();
        let exts: Vec<&str> = files[&stem].iter().map(String::as_str).collect();
        assert_eq!(exts, ["json", "wav"], "{stem}");
        let audio = std::fs::read(tmp.path().join(format!("{stem}.wav"))).expect("wav");
        assert_eq!(audio, wav.as_bytes(), "{stem}.wav is the request audio");
        let meta: Value = serde_json::from_slice(
            &std::fs::read(tmp.path().join(format!("{stem}.json"))).expect("json"),
        )
        .expect("parse json");
        assert_eq!(meta["outcome"], json!(outcome), "{meta}");
        assert_eq!(meta["turn_id"], json!(turn_id.to_string()), "{meta}");
        stems.push(stem);
    }
    let mut sorted = stems.clone();
    sorted.sort();
    assert_eq!(files_by_stem(tmp.path()).keys().cloned().collect::<Vec<_>>(), sorted);
}

// spec: activations-buffer/cap-is-configurable-at-startup
#[tokio::test]
async fn activations_cap_env_keeps_20_stems_and_21st_write_evicts_oldest() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let dir = tmp.path().to_str().unwrap().to_string();
    let _env = ActivationEnv::set(&[
        ("RADIOBOX_ACTIVATIONS_CAP", "20"),
        ("RADIOBOX_ACTIVATIONS_DIR", &dir),
    ]);

    let cfg = Config::from_env().expect("config");
    assert_eq!(cfg.activations_cap, 20);
    let state = ServerState::new(cfg).expect("server state");
    let writer = &state.activation_writer;

    let events: Vec<ActivationEvent> = (0..21).map(event).collect();
    let stems: Vec<String> = events.iter().map(stem_of).collect();
    let mut events = events.into_iter();
    for ev in events.by_ref().take(20) {
        record_and_wait(writer, tmp.path(), ev).await;
    }
    let files = files_by_stem(tmp.path());
    assert_eq!(files.len(), 20, "20 stems kept, none evicted below the cap");
    assert!(files.contains_key(&stems[0]));

    record_and_wait(writer, tmp.path(), events.next().unwrap()).await;
    wait_until("oldest stem evicted", || {
        !files_by_stem(tmp.path()).contains_key(&stems[0])
    })
    .await;
    let files = files_by_stem(tmp.path());
    assert_eq!(files.len(), 20, "exactly 20 stems after the 21st write");
    assert_eq!(files.keys().cloned().collect::<Vec<_>>(), stems[1..].to_vec());
}

// spec: activations-buffer/per-host-opt-out-disables-writes
#[tokio::test]
async fn activations_enabled_false_writes_nothing_and_logs_no_capture_claim() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cap = capture();
    let asr_url = spawn_asr_stub().await;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let dir = tmp.path().to_str().unwrap().to_string();
    let _env = ActivationEnv::set_with_asr(&asr_url, &[
        ("RADIOBOX_ACTIVATIONS_ENABLED", "false"),
        ("RADIOBOX_ACTIVATIONS_DIR", &dir),
    ]);

    cap.take();
    let cfg = Config::from_env().expect("config");
    let logs = cap.take();
    assert!(!cfg.activations_enabled);
    assert!(
        !logs.contains("activations buffer enabled"),
        "no startup line may claim capture:\n{logs}"
    );
    assert!(logs.contains("activations buffer disabled"), "{logs}");

    let state = ServerState::new(cfg).expect("server state");
    assert!(!state.activation_writer.enabled());
    // /listen traffic: success and error turns.
    for wav in [OK_WAV, FAIL_WAV, OK_WAV, FAIL_WAV] {
        post_listen(&state, Uuid::new_v4(), wav).await;
    }
    // And direct records on the server's writer.
    for i in 0..5 {
        state.activation_writer.record(event(i));
    }

    // Control: an enabled writer recording after the disabled ones. Once its
    // stem lands, any write the disabled records had spawned has had as long.
    let control = tempfile::TempDir::new().expect("tempdir");
    let control_writer = ActivationWriter::new(ActivationConfig {
        enabled: true,
        dir: control.path().to_path_buf(),
        cap: 100,
        max_wav_bytes: 400_000,
    });
    for i in 10..15 {
        record_and_wait(&control_writer, control.path(), event(i)).await;
    }

    assert_eq!(all_files(tmp.path()), Vec::<PathBuf>::new(), "no files written");
}
