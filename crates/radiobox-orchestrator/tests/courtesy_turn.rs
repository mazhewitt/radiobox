//! `/listen` end-to-end coverage for the courtesy pre-claim
//! (`.scratch/archive/courtesy-phrase-turns/01-thank-you-turns-get-an-error.md`).
//!
//! Prod turn `5806a4d7…` (2026-09-19): "thank you" ran the aggregator,
//! picked no tool, and the user heard a spoken error ~3.5 s later. These
//! lock the fix end to end: Piper is never called, no LLM is reachable, and
//! the `orch.recv` span carries `outcome=courtesy` so the turn audit can
//! count courtesy turns.
//!
//! Span capture is thread-local (`radiobox_common::span::test_capture_*`),
//! so these drive a current_thread runtime like `span_propagation.rs`.

mod http_common;

use axum::body::to_bytes;
use axum::http::StatusCode;
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_common::span::{test_capture_start, test_capture_take};
use radiobox_orchestrator::conversation::{Candidate, Clarification, ClarificationKind};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::Value;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

struct StubAsr {
    transcript: &'static str,
}

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: self.transcript.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub(transcript: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind asr stub");
    let addr = listener.local_addr().expect("asr stub addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr { transcript }))
            .serve_with_incoming(incoming)
            .await
            .expect("asr stub serve");
    });
    format!("http://{addr}")
}

fn recv_span(lines: &[String]) -> Value {
    lines
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|v| v["stage"] == "orch.recv")
        .expect("orch.recv span emitted")
}

fn closed_clarification() -> Clarification {
    Clarification {
        skill: "bbc".to_string(),
        kind: ClarificationKind::WhichStation,
        candidates: vec![Candidate {
            id: "radio4".to_string(),
            label: "Radio 4".to_string(),
        }],
        original_query: "the archers omnibus".to_string(),
        prompt_spoken: "I didn't find that — which station?".to_string(),
        rounds_used: 0,
        on_dismiss: None,
    }
}

/// A wakeword turn whose whole utterance is a courtesy phrase: claimed,
/// silent, terminal, and stamped `outcome=courtesy` on the receive span.
#[test]
fn courtesy_wakeword_turn_is_silent_and_stamps_outcome_courtesy() {
    let _guard = env_guard();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    // Nothing is listening here: if the turn reached the LLM aggregator at
    // all, it would fail and speak the no-route apology through Piper.
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (asr_url, piper, piper_calls) = rt.block_on(async {
        // NB deliberately NOT "thank you, jarvis." — a short utterance
        // ending in a j-word is already claimed by the wake-only-utterance
        // rule (`wake_phrase.rs`: whisper's rendering of "hey jarvis") and
        // short-circuits to the late-boop before routing ever runs.
        let asr_url = spawn_asr_stub("Thank you.").await;
        let (piper, calls) = spawn_piper_capturing_text().await;
        (asr_url, piper, calls)
    });

    let mut cfg = test_config();
    cfg.asr_url = asr_url;
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    // Well above the no-route threshold: a confident wake would otherwise
    // be exactly the case that DOES speak the apology.
    cfg.no_route_wake_confidence = 0.80;

    let app = router(ServerState::new(cfg).expect("server state"));
    test_capture_start();
    let response = rt.block_on(async {
        app.oneshot(multipart_listen_request(
            "rb-courtesy-1",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some("0.95"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response")
    });

    assert_eq!(response.status(), StatusCode::OK);
    let body = rt.block_on(async { to_bytes(response.into_body(), usize::MAX).await.unwrap() });
    let json: Value = serde_json::from_slice(&body).expect("listen body JSON");
    assert_eq!(json["ok"], Value::Bool(true));
    assert_eq!(
        json["tool"],
        Value::String("courtesy".to_string()),
        "courtesy turn must terminate on the courtesy claim: {json}"
    );

    let calls = piper_calls.lock().unwrap().clone();
    assert!(
        calls.is_empty(),
        "a courtesy turn must speak NOTHING — Piper was called with {calls:?}"
    );

    let span = recv_span(&test_capture_take());
    assert_eq!(
        span["attrs"]["outcome"],
        Value::String("courtesy".to_string()),
        "orch.recv must carry outcome=courtesy for the turn audit: {span}"
    );
    assert_eq!(span["attrs"]["route_path"], Value::String("claimed".into()));

    if let Some(prev) = previous_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// Inside an OPEN follow-up window, a bare courtesy phrase closes the
/// window silently — no "Okay." ack, no new turn.
#[test]
fn courtesy_inside_follow_up_window_closes_it_silently() {
    let _guard = env_guard();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    // The pre-check must resolve this without the follow-up decider.
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (asr_url, piper, piper_calls) = rt.block_on(async {
        let asr_url = spawn_asr_stub("Thank you.").await;
        let (piper, calls) = spawn_piper_capturing_text().await;
        (asr_url, piper, calls)
    });

    let mut cfg = test_config();
    cfg.asr_url = asr_url;
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();

    let state = ServerState::new(cfg).expect("server state");
    rt.block_on(async {
        state
            .conversation
            .open_follow_up(
                closed_clarification(),
                Instant::now() + Duration::from_secs(30),
                0,
            )
            .await;
    });

    let app = router(state.clone());
    let response = rt.block_on(async {
        app.oneshot(multipart_listen_request(
            "rb-courtesy-2",
            "RIFFfakeWAVE",
            Some("follow_up"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response")
    });

    assert_eq!(response.status(), StatusCode::OK);
    let body = rt.block_on(async { to_bytes(response.into_body(), usize::MAX).await.unwrap() });
    let json: Value = serde_json::from_slice(&body).expect("listen body JSON");
    assert_eq!(
        json["result"]["follow_up"],
        Value::String("courtesy".into())
    );

    let calls = piper_calls.lock().unwrap().clone();
    assert!(
        calls.is_empty(),
        "a courtesy sign-off closes the window silently — Piper got {calls:?}"
    );
    assert!(
        !rt.block_on(async { state.conversation.is_awaiting_follow_up().await }),
        "the follow-up window must be closed"
    );

    if let Some(prev) = previous_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}
