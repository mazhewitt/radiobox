//! `radiobox say "play Radio 4"` and `radiobox listen <wav>` drive the same
//! pipeline and print the same result (speech-understanding).
//!
//! The real `radiobox` binary runs against the real orchestrator router. A
//! recording middleware captures what the CLI sent and what the router
//! answered, so the `/say` body and the two results can be compared. The
//! resolver body is the generated `play/live-radio` contract, which carries
//! no `tier` — the shape a hand-typed mock would never have produced.
//!
//! `dry_run` is off: in dry-run the orchestrator never calls the resolver, so
//! the contract body would never reach the printed result.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::Request;
use axum::middleware::{self, Next};
use axum::response::Response;
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Debug, Clone)]
struct Exchange {
    path: String,
    request_body: Vec<u8>,
    response: Value,
}

async fn record(log: Arc<Mutex<Vec<Exchange>>>, req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let (parts, body) = req.into_parts();
    let request_body = axum::body::to_bytes(body, 4 * 1024 * 1024)
        .await
        .expect("read request body")
        .to_vec();
    let response = next
        .run(Request::from_parts(parts, Body::from(request_body.clone())))
        .await;
    let (parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 4 * 1024 * 1024)
        .await
        .expect("read response body");
    let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    log.lock().unwrap().push(Exchange {
        path,
        request_body,
        response: json,
    });
    Response::from_parts(parts, Body::from(bytes))
}

struct StubAsr;

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: "play Radio 4".to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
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

async fn run_cli(base_url: &str, args: Vec<String>) -> (bool, String, String) {
    let base_url = base_url.to_string();
    tokio::task::spawn_blocking(move || {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_radiobox"))
            .args(&args)
            .env("RADIOBOX_ORCHESTRATOR_URL", base_url)
            .output()
            .expect("run radiobox");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    })
    .await
    .expect("join cli")
}

fn without_heard_text(mut v: Value) -> Value {
    if let Some(obj) = v.as_object_mut() {
        obj.remove("heard_text");
    }
    v
}

// spec: speech-understanding/text-utterance-drives-the-same-pipeline-over-say
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn say_and_listen_print_heard_text_and_the_live_radio_result_alike() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "play_live_radio",
        json!({ "station": "bbc_radio_fourfm", "heard_text": "play Radio 4" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/live-radio")))
        .mount(&resolver)
        .await;
    let live: Value = contract("play/live-radio");
    assert!(live.get("tier").is_none(), "the contract carries no tier");

    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.uri();
    cfg.asr_url = spawn_asr_stub().await;
    let state = ServerState::new(cfg).expect("server state");

    let log: Arc<Mutex<Vec<Exchange>>> = Arc::new(Mutex::new(Vec::new()));
    let recorder = log.clone();
    let app = router(state).layer(middleware::from_fn(move |req: Request, next: Next| {
        record(recorder.clone(), req, next)
    }));
    let server = spawn_server(app).await;

    let (say_ok, say_out, say_err) = run_cli(
        &server.base_url,
        vec!["say".into(), "play".into(), "Radio".into(), "4".into()],
    )
    .await;
    assert!(say_ok, "say failed: {say_err}");

    let wav_dir = tempfile::tempdir().expect("tempdir");
    let wav_path = wav_dir.path().join("play-radio-4.wav");
    std::fs::write(&wav_path, pcm16k_wav(32_044)).expect("write wav");
    let (listen_ok, listen_out, listen_err) = run_cli(
        &server.base_url,
        vec!["listen".into(), wav_path.to_string_lossy().into_owned()],
    )
    .await;
    assert!(listen_ok, "listen failed: {listen_err}");

    let exchanges = log.lock().unwrap().clone();
    let say = exchanges
        .iter()
        .find(|e| e.path == "/say")
        .expect("CLI posted to /say");
    let listen = exchanges
        .iter()
        .find(|e| e.path == "/listen")
        .expect("CLI posted to /listen");

    // The CLI POSTs exactly `{ "text": "play Radio 4" }` to /say.
    let say_body: Value = serde_json::from_slice(&say.request_body).expect("say body json");
    assert_eq!(say_body, json!({ "text": "play Radio 4" }));

    // Same pipeline: same tool and same result apart from heard_text.
    assert_eq!(say.response["tool"], "play_live_radio");
    assert_eq!(say.response["tool"], listen.response["tool"]);
    assert_eq!(say.response["result"]["heard_text"], "play Radio 4");
    assert_eq!(
        without_heard_text(say.response["result"].clone()),
        without_heard_text(listen.response["result"].clone()),
    );

    for (name, out, exchange) in [("say", &say_out, say), ("listen", &listen_out, listen)] {
        let heard = exchange.response["result"]["heard_text"]
            .as_str()
            .expect("result carries heard_text");
        assert!(heard.eq_ignore_ascii_case("play Radio 4"));
        assert!(
            out.lines().any(|l| l.trim() == format!("Heard: {heard}")),
            "{name} stdout lacks the heard text: {out:?}"
        );
        assert!(
            out.lines().any(|l| l.to_lowercase().contains("playing")
                && l.contains("Radio 4")
                && !l.starts_with("Heard:")),
            "{name} stdout lacks a result line with the state and title: {out:?}"
        );
        assert!(
            !out.contains("play_live_radio"),
            "{name} stdout prints the tool name: {out:?}"
        );
    }
    assert_eq!(
        say_out
            .lines()
            .filter(|l| !l.starts_with("Heard:"))
            .collect::<Vec<_>>(),
        listen_out
            .lines()
            .filter(|l| !l.starts_with("Heard:"))
            .collect::<Vec<_>>(),
        "say and listen print the result identically"
    );
}
