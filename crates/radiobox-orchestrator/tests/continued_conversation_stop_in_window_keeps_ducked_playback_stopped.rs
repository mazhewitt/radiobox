//! `continued-conversation`: a bare "stop" spoken into an open follow-up
//! window while prior playback is ducked underneath STOPS that playback; it
//! is not a dismissal that lets the duck restore.
//!
//! Drives the real HTTP surface against one `ServerState`: `/listening/start`
//! ducks (resolver `/pause`), a follow-up window is opened on the
//! conversation entity, and the no-wake capture arrives as `source=follow_up`
//! with the transcript "stop". Every resolver request is recorded by path, so
//! a restore (`/unpause`) or a separate stop command is visible.

mod http_common;

use axum::body::to_bytes;
use axum::extract::Request as AxumRequest;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::conversation::{Candidate, Clarification, ClarificationKind};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::playback_intent::PlaybackIntent;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::Provider;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

/// ASR stub that always transcribes "stop".
struct StopAsr;

#[tonic::async_trait]
impl Asr for StopAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: "stop".to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_stop_asr() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr");
    let addr = listener.local_addr().expect("asr addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StopAsr))
            .serve_with_incoming(incoming)
            .await
            .expect("asr serve");
    });
    format!("http://{addr}")
}

/// Resolver stub recording every request path. `/pause` and `/unpause`
/// answer with the playback-envelope contract; anything else is a 404.
/// Only commands (non-GET requests) are recorded: a read such as the
/// `GET /output/zone` probe changes no playback.
async fn spawn_recording_resolver() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    let paths = Arc::new(Mutex::new(Vec::<String>::new()));
    let pause_paths = paths.clone();
    let unpause_paths = paths.clone();
    let other_paths = paths.clone();
    let app = Router::new()
        .route(
            "/pause",
            post(move || {
                let paths = pause_paths.clone();
                async move {
                    paths.lock().unwrap().push("/pause".to_string());
                    Json(contract("unpause/playing").with_field("state", json!("paused")))
                }
            }),
        )
        .route(
            "/unpause",
            post(move || {
                let paths = unpause_paths.clone();
                async move {
                    paths.lock().unwrap().push("/unpause".to_string());
                    Json(contract("unpause/playing"))
                }
            }),
        )
        .fallback(move |req: AxumRequest| {
            let paths = other_paths.clone();
            async move {
                if req.method() != axum::http::Method::GET {
                    paths.lock().unwrap().push(req.uri().path().to_string());
                }
                StatusCode::NOT_FOUND
            }
        });
    (spawn_server(app).await, paths)
}

fn which_station() -> Clarification {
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

/// WHEN the follow-up window is open with BBC playback ducked underneath AND
/// the user says "stop", THEN intent becomes `UserStopped`, the duck is never
/// restored (no `/unpause`), no separate stop goes to the resolver (the only
/// resolver call is the wake's `/pause`), the window closes and the listen
/// token is released; AND it is not a dismissal: the reply is labelled
/// `stopped` and no dismissal acknowledgement is spoken.
// spec: continued-conversation/a-stop-command-during-the-window-stops-playback-rather-than-being-dismissed
#[tokio::test]
async fn stop_in_follow_up_window_keeps_ducked_playback_stopped_and_closes_window() {
    let _guard = env_guard();
    let (resolver, paths) = spawn_recording_resolver().await;
    let (piper, spoken) = spawn_piper_capturing_text().await;

    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    cfg.asr_url = spawn_stop_asr().await;
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");
    state.conversation.note_provider_playing(Provider::Bbc).await;

    // The wake ducks playback.
    let start = router(state.clone())
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/listening/start")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .expect("listening/start");
    assert_eq!(start.status(), StatusCode::OK);
    assert!(state.conversation.current().await.is_some());
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));

    // A follow-up window is open over the ducked playback.
    state
        .conversation
        .open_follow_up(which_station(), Instant::now() + Duration::from_secs(30), 0)
        .await;
    assert!(state.conversation.is_awaiting_follow_up().await);

    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-fu-stop",
            "RIFFfakeWAVE",
            Some("follow_up"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body bytes");
    let body: Value = serde_json::from_slice(&bytes).expect("json");

    // Recorded as a stop, not a dismissal.
    assert_eq!(body["result"]["follow_up"], json!("stopped"), "body: {body}");
    assert!(
        matches!(state.conversation.intent().await, PlaybackIntent::UserStopped),
        "the stop is recorded as UserStopped"
    );
    let said = spoken.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert!(
        !said.iter().any(|t| t.contains("Okay.")),
        "no dismissal ack: {said:?}"
    );

    // The window closes and the listen window is released.
    assert!(!state.conversation.is_awaiting_follow_up().await);
    assert_eq!(state.conversation.current().await, None);

    // The ducked playback is never resumed, and no separate stop is sent:
    // the wake's duck is the only resolver call.
    assert_eq!(
        paths.lock().unwrap().clone(),
        vec!["/pause".to_string()],
        "stream stays paused, no resume and no stop command"
    );
}
