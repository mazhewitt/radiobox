//! `continued-conversation`: what a follow-up window does with cross-talk,
//! with "stop" and with its deadline, driven end to end through the real
//! HTTP surface against one `ServerState`.
//!
//! Every remote service is a stub that records what it was asked: the
//! resolver (duck, restore, plays), Ollama (decider and scoped extraction),
//! Piper and the satellite (spoken acks and canned clips). The tests assert
//! on those records, so "the fallback does not run" means no play request
//! and no skill re-entry reached a stub, and "silent" means neither Piper
//! nor the satellite was asked to make a sound.

mod http_common;

use axum::body::to_bytes;
use axum::extract::OriginalUri;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::conversation::{
    Candidate, Clarification, ClarificationKind, Phase, PlaybackIntent,
};
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::Provider;
use radiobox_voice::skill::DismissFallback;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

/// Only the follow-up decider's closed-window prompt carries this menu line.
const DECIDER_PROMPT_MARKER: &str = "answer:<id>";

/// ASR stub returning the scripted transcripts in order, one per call.
struct ScriptedAsr {
    script: Arc<Mutex<VecDeque<&'static str>>>,
}

#[tonic::async_trait]
impl Asr for ScriptedAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        let transcript = self
            .script
            .lock()
            .expect("script lock")
            .pop_front()
            .expect("ASR called more times than scripted");
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: transcript.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_scripted_asr(script: &[&'static str]) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr");
    let addr = listener.local_addr().expect("asr addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    let script = Arc::new(Mutex::new(script.iter().copied().collect()));
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(ScriptedAsr { script }))
            .serve_with_incoming(incoming)
            .await
            .expect("asr serve");
    });
    format!("http://{addr}")
}

type Paths = Arc<Mutex<Vec<String>>>;

fn snapshot(paths: &Paths) -> Vec<String> {
    paths.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn record(paths: &Paths, path: &str) {
    paths
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(path.to_string());
}

/// Resolver stub recording every request path. `/pause` and `/unpause` (the
/// duck and its restore) and `/play` answer with their contracts; anything
/// else is recorded and refused.
async fn spawn_recording_resolver() -> (TestServer, Paths) {
    let paths: Paths = Arc::new(Mutex::new(Vec::new()));
    let (p1, p2, p3, p4, p5) = (
        paths.clone(),
        paths.clone(),
        paths.clone(),
        paths.clone(),
        paths.clone(),
    );
    let app = Router::new()
        .route(
            "/pause",
            post(move || async move {
                record(&p1, "/pause");
                Json(contract("unpause/playing").with_field("state", json!("paused")))
            }),
        )
        .route(
            "/unpause",
            post(move || async move {
                record(&p2, "/unpause");
                Json(contract("unpause/playing"))
            }),
        )
        .route(
            "/play",
            post(move || async move {
                record(&p3, "/play");
                Json(contract("play/live-radio"))
            }),
        )
        .route(
            "/state",
            get(move || async move {
                record(&p4, "/state");
                Json(contract("state/idle"))
            }),
        )
        .fallback(move |OriginalUri(uri): OriginalUri| async move {
            record(&p5, uri.path());
            StatusCode::NOT_FOUND
        });
    (spawn_server(app).await, paths)
}

/// Satellite stub recording every request path (canned clips, chimes,
/// cancel-acks): any sound the orchestrator asks the box to make.
async fn spawn_recording_satellite() -> (TestServer, Paths) {
    let paths: Paths = Arc::new(Mutex::new(Vec::new()));
    let tracked = paths.clone();
    let app = Router::new().fallback(move |OriginalUri(uri): OriginalUri| {
        let tracked = tracked.clone();
        async move {
            record(&tracked, uri.path());
            (StatusCode::ACCEPTED, Json(json!({ "dispatched": true })))
        }
    });
    (spawn_server(app).await, paths)
}

/// What the Ollama stub was asked.
#[derive(Clone, Default)]
struct OllamaSeen {
    decider_calls: Arc<AtomicUsize>,
    other_calls: Arc<AtomicUsize>,
}

/// Ollama stub: the decider calls a reply naming "feed the cat" `unrelated`
/// and anything else `answer:radio4`; every other chat (bbc's scoped
/// extraction on a re-entry) plays the live station it was re-entered with.
async fn spawn_recording_ollama() -> (TestServer, OllamaSeen) {
    let seen = OllamaSeen::default();
    let tracked = seen.clone();
    let reply = |message: Value| {
        Json(json!({ "message": message, "done": true, "done_reason": "stop" }))
    };
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move |Json(payload): Json<Value>| {
                let seen = tracked.clone();
                async move {
                    let text = payload.to_string();
                    if text.contains(DECIDER_PROMPT_MARKER) {
                        seen.decider_calls.fetch_add(1, Ordering::SeqCst);
                        let verdict = if text.contains("feed the cat") {
                            "unrelated"
                        } else {
                            "answer:radio4"
                        };
                        return reply(json!({ "role": "assistant", "content": verdict }));
                    }
                    seen.other_calls.fetch_add(1, Ordering::SeqCst);
                    let utterance = payload["messages"]
                        .as_array()
                        .and_then(|msgs| msgs.iter().rev().find(|m| m["role"] == "user"))
                        .and_then(|m| m["content"].as_str())
                        .unwrap_or_default()
                        .to_string();
                    reply(json!({
                        "role": "assistant",
                        "tool_calls": [{
                            "function": {
                                "name": "play_live_radio",
                                "arguments": { "station": utterance, "heard_text": utterance }
                            }
                        }]
                    }))
                }
            }),
        );
    (spawn_server(app).await, seen)
}

struct OllamaEnv(Option<String>);

impl Drop for OllamaEnv {
    fn drop(&mut self) {
        match self.0.take() {
            Some(prev) => std::env::set_var("OLLAMA_BASE_URL", prev),
            None => std::env::remove_var("OLLAMA_BASE_URL"),
        }
    }
}

struct Rig {
    state: Arc<ServerState>,
    resolver_paths: Paths,
    satellite_paths: Paths,
    spoken: Arc<Mutex<Vec<String>>>,
    ollama: OllamaSeen,
    _resolver: TestServer,
    _satellite: TestServer,
    _piper: TestServer,
    _ollama: TestServer,
    _ollama_env: OllamaEnv,
}

impl Rig {
    fn spoken(&self) -> Vec<String> {
        self.spoken.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn plays(&self) -> Vec<String> {
        snapshot(&self.resolver_paths)
            .into_iter()
            .filter(|p| p.starts_with("/play"))
            .collect()
    }

    fn unpauses(&self) -> usize {
        snapshot(&self.resolver_paths)
            .iter()
            .filter(|p| p.as_str() == "/unpause")
            .count()
    }
}

/// BBC playback is active and a wake has ducked it (`/listening/start`), so
/// the listen window is held; `script` answers the follow-up captures.
async fn ducked_rig(script: &[&'static str]) -> Rig {
    let (ollama, seen) = spawn_recording_ollama().await;
    let ollama_env = OllamaEnv(std::env::var("OLLAMA_BASE_URL").ok());
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);
    let (resolver, resolver_paths) = spawn_recording_resolver().await;
    let (satellite, satellite_paths) = spawn_recording_satellite().await;
    let (piper, spoken) = spawn_piper_capturing_text().await;

    let mut cfg = config_with_tts_satellite(&piper.base_url, &satellite.base_url);
    cfg.resolver_url = resolver.base_url.clone();
    cfg.asr_url = spawn_scripted_asr(script).await;
    let state = ServerState::new(cfg).expect("server state");
    state.conversation.note_provider_playing(Provider::Bbc).await;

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
    assert!(
        matches!(
            state.conversation.intent().await,
            PlaybackIntent::ListenDucked { .. }
        ),
        "the wake ducked the playing BBC audio"
    );
    assert!(snapshot(&resolver_paths).contains(&"/pause".to_string()));
    Rig {
        state,
        resolver_paths,
        satellite_paths,
        spoken,
        ollama: seen,
        _resolver: resolver,
        _satellite: satellite,
        _piper: piper,
        _ollama: ollama,
        _ollama_env: ollama_env,
    }
}

async fn listen_follow_up(state: &Arc<ServerState>) -> Value {
    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-cc-fallback",
            "RIFFfakeWAVE",
            Some("follow_up"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body bytes");
    serde_json::from_slice(&body).expect("json")
}

/// The satellite's own window timer ran out: it POSTs `/listening/cancel`
/// with the token that opened the window. That is the whole of an expiry.
async fn cancel_on_deadline(state: &Arc<ServerState>) {
    let token = state
        .conversation
        .current()
        .await
        .expect("the window is held under a listen token");
    let cancel = axum::http::Request::builder()
        .method("POST")
        .uri("/listening/cancel")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(format!(r#"{{"token":{token}}}"#)))
        .expect("cancel request");
    let response = router(state.clone())
        .oneshot(cancel)
        .await
        .expect("listening/cancel");
    assert_eq!(response.status(), StatusCode::OK);
}

/// The unheard-episode offer with its declared fallback: "no" plays the
/// latest episode instead.
fn offer_with_fallback() -> Clarification {
    Clarification {
        skill: "bbc".to_string(),
        kind: ClarificationKind::PickFrom,
        candidates: vec![Candidate {
            id: "episode-b006qk11-m0002".to_string(),
            label: "Less Ordinary, Is every card shuffle unique?".to_string(),
        }],
        original_query: "less ordinary".to_string(),
        prompt_spoken: "You've already listened to the latest episode. Would you like me to find one you haven't listened to?".to_string(),
        rounds_used: 0,
        on_dismiss: Some(DismissFallback::RunCandidate {
            candidate: Candidate {
                id: "episode-b006qk11-m0001".to_string(),
                label: "Less Ordinary, Bare minimum".to_string(),
            },
        }),
    }
}

fn which_station() -> Clarification {
    Clarification {
        skill: "bbc".to_string(),
        kind: ClarificationKind::WhichStation,
        candidates: vec![
            Candidate {
                id: "radio4".to_string(),
                label: "Radio 4".to_string(),
            },
            Candidate {
                id: "radio2".to_string(),
                label: "Radio 2".to_string(),
            },
        ],
        original_query: "play the radio".to_string(),
        prompt_spoken: "Which station would you like to play?".to_string(),
        rounds_used: 0,
        on_dismiss: None,
    }
}

/// Cross-talk is discarded, the window stays open with the round unspent,
/// and the real answer that follows before the deadline resolves and plays.
// spec: continued-conversation/cross-talk-before-a-real-answer-does-not-close-the-window-or-burn-the-round
#[tokio::test]
async fn cross_talk_then_a_real_answer_keeps_the_window_and_the_round_and_plays() {
    let _guard = env_guard();
    let rig = ducked_rig(&["did you remember to feed the cat", "Radio 4."]).await;
    let session = rig.state.conversation.session_id().await;
    let epoch_before = rig.state.conversation.epoch().await;
    rig.state
        .conversation
        .open_follow_up(which_station(), Instant::now() + Duration::from_secs(30), 0)
        .await;

    let discarded = listen_follow_up(&rig.state).await;

    assert_eq!(discarded["result"]["follow_up"], json!("discarded"), "{discarded}");
    assert_eq!(discarded["result"]["expecting_followup"], json!(true), "{discarded}");
    assert!(
        rig.state.conversation.is_awaiting_follow_up().await,
        "the discard must not close the window"
    );
    let pending = rig.state.conversation.pending().await.expect("still pending");
    assert_eq!(pending.rounds_used, 0, "the discard spent no round");
    assert_eq!(
        rig.state.conversation.epoch().await,
        epoch_before,
        "the discard ran no turn"
    );
    assert!(rig.plays().is_empty(), "cross-talk plays nothing");

    let answered = listen_follow_up(&rig.state).await;

    assert_eq!(answered["ok"], json!(true), "{answered}");
    assert_eq!(answered["tool"], json!("play_live_radio"), "{answered}");
    assert_eq!(
        rig.ollama.decider_calls.load(Ordering::SeqCst),
        2,
        "the answer was judged against the still-open window"
    );
    assert_eq!(rig.plays(), vec!["/play".to_string()], "the answer runs once");
    assert_eq!(rig.state.conversation.session_id().await, session);
    assert_eq!(
        rig.state.conversation.epoch().await,
        epoch_before + 1,
        "the answer is the round's one follow-up turn"
    );
    assert!(!rig.state.conversation.is_awaiting_follow_up().await);
}

/// "stop" into a window that declares a fallback, with BBC ducked under it:
/// playback is stopped (never restored), the window closes, and the
/// fallback episode does not play.
// spec: continued-conversation/stop-still-wins-over-a-fallback
#[tokio::test]
async fn stop_in_a_window_with_a_fallback_stops_playback_and_runs_no_fallback() {
    let _guard = env_guard();
    let rig = ducked_rig(&["stop"]).await;
    let epoch_before = rig.state.conversation.epoch().await;
    rig.state
        .conversation
        .open_follow_up(offer_with_fallback(), Instant::now() + Duration::from_secs(30), 0)
        .await;

    let body = listen_follow_up(&rig.state).await;

    assert_eq!(body["result"]["follow_up"], json!("stopped"), "{body}");
    assert!(matches!(
        rig.state.conversation.intent().await,
        PlaybackIntent::UserStopped
    ));
    assert_eq!(rig.unpauses(), 0, "the ducked playback must not be restored");
    assert!(!rig.state.conversation.is_awaiting_follow_up().await);
    assert!(matches!(rig.state.conversation.phase().await, Phase::Idle));
    assert!(rig.state.conversation.pending().await.is_none());
    assert!(rig.plays().is_empty(), "the fallback must not play: {:?}", rig.plays());
    assert_eq!(
        rig.ollama.other_calls.load(Ordering::SeqCst),
        0,
        "bbc is never re-entered with the fallback"
    );
    assert_eq!(rig.state.conversation.epoch().await, epoch_before);
}

/// A window (with or without a fallback) reaching its deadline with no
/// reply closes and returns the conversation to idle with no sound at all,
/// while a "no thanks" into the same kind of window is acknowledged aloud.
/// With a fallback declared, expiry still does not run it.
// spec: continued-conversation/deadline-expiry-ignores-the-fallback
// spec: continued-conversation/the-window-closes-silently-on-deadline-expiry
#[tokio::test]
async fn deadline_expiry_closes_silently_and_ignores_the_fallback() {
    for clarification in [which_station(), offer_with_fallback()] {
        let _guard = env_guard();
        let rig = ducked_rig(&[]).await;
        let epoch_before = rig.state.conversation.epoch().await;
        rig.state
            .conversation
            .open_follow_up(clarification.clone(), Instant::now() - Duration::from_millis(1), 0)
            .await;

        cancel_on_deadline(&rig.state).await;

        let kind = clarification.kind;
        assert!(!rig.state.conversation.is_awaiting_follow_up().await, "{kind:?}");
        assert!(rig.state.conversation.pending().await.is_none(), "{kind:?}");
        assert!(matches!(rig.state.conversation.phase().await, Phase::Idle));
        assert_eq!(rig.state.conversation.current().await, None, "{kind:?}");
        assert!(rig.spoken().is_empty(), "expiry spoke: {:?}", rig.spoken());
        assert!(
            snapshot(&rig.satellite_paths).is_empty(),
            "expiry made a sound on the satellite: {:?}",
            snapshot(&rig.satellite_paths)
        );
        assert!(rig.plays().is_empty(), "expiry played: {:?}", rig.plays());
        assert_eq!(rig.ollama.other_calls.load(Ordering::SeqCst), 0, "{kind:?}");
        assert_eq!(rig.ollama.decider_calls.load(Ordering::SeqCst), 0, "{kind:?}");
        assert_eq!(rig.state.conversation.epoch().await, epoch_before, "{kind:?}");
    }

    // The contrast: an explicit dismissal of a no-fallback window is acked.
    let _guard = env_guard();
    let rig = ducked_rig(&["no thanks"]).await;
    rig.state
        .conversation
        .open_follow_up(which_station(), Instant::now() + Duration::from_secs(30), 0)
        .await;
    let body = listen_follow_up(&rig.state).await;
    assert_eq!(body["result"]["follow_up"], json!("dismissed"), "{body}");
    assert!(
        !rig.spoken().is_empty() || !snapshot(&rig.satellite_paths).is_empty(),
        "a dismissal is acknowledged aloud, unlike expiry"
    );
}

/// The unheard-episode offer ("find one you haven't listened to?") reaching
/// its deadline with no reply: neither the offered episode nor the declared
/// "no" fallback (the latest) is played, nothing is spoken or chimed, and the
/// window closes back to idle.
// spec: episode-navigation/silence-plays-nothing
#[tokio::test]
async fn an_unanswered_episode_offer_plays_nothing_and_closes_silently_at_its_deadline() {
    let _guard = env_guard();
    let rig = ducked_rig(&[]).await;
    let epoch_before = rig.state.conversation.epoch().await;
    rig.state
        .conversation
        .open_follow_up(offer_with_fallback(), Instant::now() - Duration::from_millis(1), 0)
        .await;
    assert!(
        rig.state.conversation.live_follow_up().await.is_none(),
        "past its deadline the offer can no longer take an answer"
    );

    cancel_on_deadline(&rig.state).await;

    assert!(rig.plays().is_empty(), "an unanswered offer played: {:?}", rig.plays());
    assert_eq!(
        rig.ollama.other_calls.load(Ordering::SeqCst),
        0,
        "bbc is never re-entered with the offered episode or the fallback"
    );
    assert_eq!(rig.ollama.decider_calls.load(Ordering::SeqCst), 0);
    assert_eq!(rig.state.conversation.epoch().await, epoch_before, "no turn ran");
    assert!(!rig.state.conversation.is_awaiting_follow_up().await);
    assert!(rig.state.conversation.pending().await.is_none());
    assert!(matches!(rig.state.conversation.phase().await, Phase::Idle));
    assert!(rig.spoken().is_empty(), "expiry spoke: {:?}", rig.spoken());
    assert!(
        snapshot(&rig.satellite_paths).is_empty(),
        "expiry made a sound on the satellite: {:?}",
        snapshot(&rig.satellite_paths)
    );
}
