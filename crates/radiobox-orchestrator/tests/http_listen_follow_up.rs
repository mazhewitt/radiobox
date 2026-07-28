//! `/listen` end-to-end coverage for the no-wake follow-up EXECUTOR (Group 3).
//!
//! These exercise the `source=follow_up` branch of `post_listen` through the
//! real router with a stubbed Ollama decider (TEST_STRATEGY layer 3). The
//! exhaustive routing/state matrix is the pure-function suite in
//! `crate::follow_up`; these lock the integration wiring the pure tests
//! cannot reach: the live-window gate, the decider call, and the
//! keep-listening (Discard) response shape.

mod http_common;

use axum::body::to_bytes;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::conversation::{Candidate, Clarification, ClarificationKind};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

/// An Ollama stub whose `/api/chat` always returns the given text content —
/// used to pin the follow-up decider's verdict deterministically.
async fn spawn_ollama_returning_text(content: &'static str) -> TestServer {
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move || async move {
                Json(json!({
                    "message": { "role": "assistant", "content": content },
                    "done": true,
                    "done_reason": "stop"
                }))
            }),
        );
    spawn_server(app).await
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
    }
}

async fn result_json(response: axum::response::Response) -> Value {
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body bytes");
    serde_json::from_slice(&body).expect("json")
}

/// An `unrelated` reply into an open window is DISCARDED: the window stays
/// open (round not consumed), the duck is held, and the response tells the
/// satellite to keep listening for the remaining window.
#[tokio::test]
async fn follow_up_unrelated_reply_keeps_window_open() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_text("unrelated").await;
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let state = ServerState::new(test_config()).expect("server state");
    // Open a live follow-up window directly on the conversation entity.
    state
        .conversation
        .open_follow_up(
            closed_clarification(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;
    assert!(state.conversation.is_awaiting_follow_up().await);

    let app = router(state.clone());
    let response = app
        .oneshot(multipart_listen_request(
            "rb-fu-1",
            "RIFFfakeWAVE",
            Some("follow_up"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);

    let body = result_json(response).await;
    assert_eq!(body["ok"], json!(true));
    assert_eq!(body["result"]["follow_up"], json!("discarded"));
    // Keep-listening: the satellite is told to re-arm for the remaining window.
    assert_eq!(body["result"]["expecting_followup"], json!(true));

    // The window stayed OPEN — a discard does not consume the round.
    assert!(
        state.conversation.is_awaiting_follow_up().await,
        "an unrelated reply must NOT close the window"
    );

    if let Some(prev) = previous {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// A `source=follow_up` request with NO open window (10.1) is handled as an
/// ordinary utterance — the follow-up branch is skipped entirely (no
/// `follow_up: discarded` marker, no stale-`pending` match).
#[tokio::test]
async fn follow_up_source_with_no_open_window_is_ordinary() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_text("unrelated").await;
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let state = ServerState::new(test_config()).expect("server state");
    assert!(!state.conversation.is_awaiting_follow_up().await);

    let app = router(state.clone());
    let response = app
        .oneshot(multipart_listen_request(
            "rb-fu-2",
            "RIFFfakeWAVE",
            Some("follow_up"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");

    // Handled by the ordinary pipeline — NOT the follow-up keep-listening path.
    let body = result_json(response).await;
    assert_ne!(
        body["result"]["follow_up"],
        json!("discarded"),
        "with no open window, the follow-up branch must be skipped"
    );
    assert!(!state.conversation.is_awaiting_follow_up().await);

    if let Some(prev) = previous {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// Stub gRPC ASR service — mirrors the pattern in
/// `radiobox-asr-client/tests/channel_reuse.rs`.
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

/// Prod incident 2026-07-08: a follow-up transcript that is ONLY the
/// wake phrase ("hey jarvis.") must be stripped and short-circuited to
/// the wakeword `stripped_empty` path — NOT routed as a follow-up
/// command and NOT sent to the LLM. See
/// .scratch/voice-turn-mixup/01-followup-wake-prefix-not-stripped.md
#[tokio::test]
async fn follow_up_wake_phrase_only_transcript_short_circuits_to_stripped_empty() {
    let _guard = env_guard();
    let asr_url = spawn_asr_stub("hey jarvis.").await;

    let mut config = test_config();
    config.asr_url = asr_url;

    let state = ServerState::new(config).expect("server state");
    state
        .conversation
        .open_follow_up(
            closed_clarification(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;
    assert!(state.conversation.is_awaiting_follow_up().await);

    let app = router(state.clone());
    let response = app
        .oneshot(multipart_listen_request(
            "rb-fu-wake-only",
            "RIFFfakeWAVE",
            Some("follow_up"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);

    let body = result_json(response).await;
    assert_eq!(body["ok"], json!(true));
    assert_eq!(
        body["result"],
        json!({ "stripped_empty": true }),
        "a follow-up transcript that is only the wake phrase must short-circuit \
         to the stripped_empty shape, not be routed as a follow-up command"
    );
}

/// Prod incident 2026-07-08, turn `6ca378f0-ea8a-4695-9b7d-7074770c8d76`:
/// Whisper transcribed the box's own listening boop as literally "(beep)".
/// A transcript that is ONLY a non-speech annotation must be discarded —
/// short-circuited to the stripped_empty shape — NOT routed to a skill.
/// See .scratch/voice-turn-mixup/02-non-speech-transcript-routed.md
#[tokio::test]
async fn wakeword_non_speech_only_transcript_short_circuits_to_stripped_empty() {
    let _guard = env_guard();
    let asr_url = spawn_asr_stub("(beep)").await;

    let mut config = test_config();
    config.asr_url = asr_url;

    let state = ServerState::new(config).expect("server state");

    let app = router(state.clone());
    let response = app
        .oneshot(multipart_listen_request(
            "rb-non-speech-1",
            "RIFFfakeWAVE",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);

    let body = result_json(response).await;
    assert_eq!(body["ok"], json!(true));
    assert_eq!(
        body["result"],
        json!({ "stripped_empty": true }),
        "a transcript that is only a non-speech annotation (e.g. \"(beep)\") \
         must short-circuit to the stripped_empty shape, not be routed to a skill"
    );
}

/// The BBC on-demand "did you mean" clarification, as `skills::bbc` builds it:
/// closed, `PickFrom`, candidate-backed, ids = resolver `programme_id`s.
fn pick_from_clarification() -> Clarification {
    Clarification {
        skill: "bbc".to_string(),
        kind: ClarificationKind::PickFrom,
        candidates: vec![
            Candidate {
                id: "p02nrss1".to_string(),
                label: "More or Less".to_string(),
            },
            Candidate {
                id: "b006qk11".to_string(),
                label: "Less Ordinary".to_string(),
            },
        ],
        original_query: "moral less".to_string(),
        prompt_spoken: "I'm not sure. Did you mean More or Less or Less Ordinary?".to_string(),
        rounds_used: 0,
    }
}

/// **D2 — silence refuses**, asserted for a `PickFrom` specifically.
///
/// The window-expiry machinery predates this change and is shared with the open
/// `RepeatThat` prompts, so it was never re-exercised with a closed,
/// candidate-backed clarification. That matters more here than anywhere else it
/// is used: `PickFrom` is the only clarification whose expiry backs a safety
/// guarantee — that a sound-alike never plays without a human saying yes. If a
/// closed window ever fell through to "resolve the best candidate anyway" on
/// deadline, the change would have reintroduced the blind play it removed, and
/// nothing would have failed.
///
/// The gate is `live_follow_up()`, which requires `AwaitingFollowUp` AND a
/// deadline in the future. Past the deadline it returns `None`, so no
/// `answer:<id>` can be resolved against the offered set and nothing from that
/// set can be played — the reply is handled as an ordinary utterance instead.
#[tokio::test]
async fn a_pick_from_window_that_expires_resolves_nothing_and_plays_nothing() {
    let _guard = env_guard();
    let state = ServerState::new(test_config()).expect("server state");

    // Sanity: a LIVE PickFrom window is offered to the executor, candidates and
    // all — so the `None` below is expiry, not a closed kind being rejected.
    state
        .conversation
        .open_follow_up(
            pick_from_clarification(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;
    let live = state
        .conversation
        .live_follow_up()
        .await
        .expect("a live PickFrom window must be visible to the executor");
    assert_eq!(live.0.kind, ClarificationKind::PickFrom);
    assert_eq!(live.0.candidates.len(), 2);
    state.conversation.close_follow_up().await;

    // Now the same window, expired: the user said nothing before the deadline.
    state
        .conversation
        .open_follow_up(
            pick_from_clarification(),
            Instant::now() - Duration::from_millis(1),
            0,
        )
        .await;
    assert!(
        state.conversation.live_follow_up().await.is_none(),
        "an expired PickFrom window is still LIVE — silence could resolve an answer"
    );

    // …and a `source=follow_up` request arriving after the deadline is NOT
    // treated as an answer: no follow-up resolution marker, and nothing from the
    // offered set is played.
    let app = router(state.clone());
    let response = app
        .oneshot(multipart_listen_request(
            "rb-pickfrom-expired",
            "RIFFfakeWAVE",
            Some("follow_up"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    let body = result_json(response).await;
    assert!(
        body["result"]["follow_up"].is_null(),
        "an expired window produced a follow-up resolution: {body}"
    );
    let rendered = body.to_string();
    for offered in ["p02nrss1", "b006qk11", "More or Less", "Less Ordinary"] {
        assert!(
            !rendered.contains(offered),
            "an unanswered PickFrom played or echoed an offered candidate ({offered}): {body}"
        );
    }
}
