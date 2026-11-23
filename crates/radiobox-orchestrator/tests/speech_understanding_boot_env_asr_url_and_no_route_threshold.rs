//! `speech-understanding` startup env: a missing `RADIOBOX_ASR_URL` stops the
//! real `radiobox server` binary before it serves HTTP, and
//! `RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE` read through `Config::from_env` is the
//! threshold the `/listen` no-route backstop gates on.
//!
//! Own binary: the threshold test mutates process env (serialised by
//! `env_guard`).

mod http_common;

use std::net::TcpListener as StdTcpListener;
use std::process::{Command, Stdio};

use axum::http::StatusCode;
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

// spec: speech-understanding/listen-with-no-asr-url-fails-fast-at-boot
#[test]
fn server_with_asr_url_unset_exits_non_zero_naming_the_var_without_serving() {
    // A free port for the server to bind, were it (wrongly) to get that far.
    let port = {
        let probe = StdTcpListener::bind("127.0.0.1:0").expect("probe bind");
        probe.local_addr().expect("probe addr").port()
    };
    let listen = format!("127.0.0.1:{port}");

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_radiobox"));
    cmd.arg("server")
        .env_clear()
        .env("RADIOBOX_HTTP_LISTEN", &listen)
        .env("RUST_LOG", "info")
        .stdin(Stdio::null());
    if let Ok(path) = std::env::var("PATH") {
        cmd.env("PATH", path);
    }
    if let Ok(home) = std::env::var("HOME") {
        cmd.env("HOME", home);
    }
    let output = cmd.output().expect("run radiobox server");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        !output.status.success() && output.status.code().is_some(),
        "server must exit non-zero; status={:?}\nstdout={stdout}\nstderr={stderr}",
        output.status
    );
    assert!(
        stderr.contains("RADIOBOX_ASR_URL"),
        "config error must name RADIOBOX_ASR_URL; stderr={stderr}"
    );
    assert!(
        !stdout.contains("listening") && !stderr.contains("listening"),
        "server must not start listening; stdout={stdout}\nstderr={stderr}"
    );
    // The port it was told to serve on was never taken: we can still bind it.
    StdTcpListener::bind(&listen).expect("listen port must still be free");
}

struct StubAsr;

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: "hey jarvis tell me about otters".to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub() -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind asr stub");
    let addr = listener.local_addr().expect("asr stub addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr))
            .serve_with_incoming(incoming)
            .await
            .expect("asr stub serve");
    });
    format!("http://{addr}")
}

fn restore_env(name: &str, previous: Option<String>) {
    match previous {
        Some(v) => std::env::set_var(name, v),
        None => std::env::remove_var(name),
    }
}

// spec: speech-understanding/threshold-is-env-tunable
#[tokio::test]
async fn no_route_wake_confidence_env_095_keeps_a_090_wakeword_miss_silent() {
    let _guard = env_guard();
    let asr_url = spawn_asr_stub().await;
    let ollama = spawn_prose_ollama_stub().await;
    let (piper, piper_texts) = spawn_piper_capturing_text().await;
    let (resolver, _resolver_requests) = spawn_unpause_tracking_resolver().await;

    let prev_threshold = std::env::var("RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE").ok();
    let prev_asr = std::env::var("RADIOBOX_ASR_URL").ok();
    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE", "0.95");
    std::env::set_var("RADIOBOX_ASR_URL", &asr_url);
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let env_cfg = Config::from_env();
    restore_env("RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE", prev_threshold);
    restore_env("RADIOBOX_ASR_URL", prev_asr);
    let env_cfg = env_cfg.expect("Config::from_env");
    assert_eq!(env_cfg.no_route_wake_confidence, 0.95);

    // The env-parsed threshold drives the real handler; everything else is
    // the shared offline test config pointed at the stubs.
    let mut cfg = test_config();
    cfg.no_route_wake_confidence = env_cfg.no_route_wake_confidence;
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    cfg.asr_url = asr_url;

    let state = ServerState::new(cfg).expect("server state");
    let response = router(state)
        .oneshot(multipart_listen_request(
            "rb-threshold-env",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some("0.90"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response");
    restore_env("OLLAMA_BASE_URL", prev_ollama);
    assert_eq!(response.status(), StatusCode::OK);

    assert!(
        piper_texts.lock().unwrap().is_empty(),
        "0.90 < 0.95: nothing may be spoken, got {:?}",
        piper_texts.lock().unwrap()
    );
}
