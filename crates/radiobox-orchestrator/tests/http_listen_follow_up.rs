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
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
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
        on_dismiss: None,
    }
}

async fn result_json(response: axum::response::Response) -> Value {
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body bytes");
    serde_json::from_slice(&body).expect("json")
}

/// An `unrelated` reply the class-2 command arm CANNOT route is discarded:
/// the window stays open (round not consumed), the duck is held, and the
/// response tells the satellite to keep listening for the remaining window.
///
/// Since `.scratch/archive/follow-up-window-real-command-discarded/01` the
/// `unrelated` verdict itself is not terminal — the protection asserted here
/// is now the command arm's guardrail (nothing claims this utterance, no
/// picker is configured in `test_config`), not a terminal discard.
// spec: continued-conversation/out-of-context-cross-talk-is-discarded
// spec: speech-understanding/a-follow-up-transcript-that-is-neither-a-command-nor-an-answer-is-unresolved-in-context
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

/// `.scratch/archive/follow-up-window-real-command-discarded/01` — a REAL command
/// spoken into an open yes/no window, which the decider mislabels
/// `unrelated`, must fall through to normal routing and RUN as a new
/// same-session turn; the window closes.
///
/// The decider stub answers `unrelated` for every `/api/chat` call. The
/// utterance ("bbc radio 4") is claimed by the BBC skill's REGEX claim, so
/// phase 1 of `route_picker_only` routes it without any further LLM call —
/// which also proves the fall-through does not double-charge the decider.
#[tokio::test]
async fn an_unrelated_verdict_on_a_real_command_runs_it_and_closes_the_window() {
    let _guard = env_guard();
    let (resolver, probe) = spawn_answer_resolver_stub().await;
    let ollama = spawn_ollama_returning_text("unrelated").await;
    let asr_url = spawn_asr_stub("bbc radio 4").await;

    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let state = ServerState::new(answering_config(resolver.base_url.clone(), asr_url))
        .expect("server state");
    state
        .conversation
        .open_follow_up(
            closed_clarification(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;

    let app = router(state.clone());
    let response = app
        .oneshot(multipart_listen_request(
            "rb-fu-fallthrough",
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

    assert_ne!(
        body["result"]["follow_up"],
        json!("discarded"),
        "a routable command must not be discarded just because the decider \
         called it unrelated: {body}"
    );
    assert_eq!(
        probe.legacy_plays.load(Ordering::SeqCst),
        1,
        "the mislabelled command must actually run (one live /play): {body}"
    );
    assert!(
        !state.conversation.is_awaiting_follow_up().await,
        "a resolved fall-through closes the window: {body}"
    );
}

/// The cross-talk guarantee that `.scratch/follow-up-window-real-command-
/// discarded/01` now leans on, proven through a REAL configured picker rather
/// than a hand-fed `decide_command_arm(false, false)`: the decider says
/// `unrelated`, the utterance is not regex-claimed by any skill, and the
/// picker LLM answers with junk (`InvalidResponse`) — the command arm must
/// discard it, keep the window open, and run nothing.
///
/// One Ollama stub serves both LLM calls: "unrelated" is the decider's
/// verdict, and — because it is not a skill id — the picker's invalid token.
// spec: continued-conversation/a-command-that-cannot-be-confidently-routed-is-dropped-not-guessed
#[tokio::test]
async fn cross_talk_the_picker_cannot_route_is_discarded_through_the_real_guardrail() {
    cross_talk_is_discarded_with(
        "unrelated",
        "rb-fu-crosstalk-invalid",
        "the picker answered with an invalid token",
    )
    .await;
}

/// Same guardrail, other arm: the picker confidently picks the AGGREGATOR
/// (`llm_fallthrough`), which the no-wake path must never run.
// spec: continued-conversation/a-command-that-cannot-be-confidently-routed-is-dropped-not-guessed
// spec: speech-understanding/a-follow-up-transcript-that-is-neither-a-command-nor-an-answer-is-unresolved-in-context
#[tokio::test]
async fn cross_talk_the_picker_sends_to_the_aggregator_is_discarded() {
    cross_talk_is_discarded_with(
        "llm_fallthrough",
        "rb-fu-crosstalk-aggregator",
        "the picker picked the aggregator id",
    )
    .await;
}

async fn cross_talk_is_discarded_with(
    ollama_reply: &'static str,
    turn_id: &'static str,
    case: &str,
) {
    let _guard = env_guard();
    let (resolver, probe) = spawn_answer_resolver_stub().await;
    // Decider: for "llm_fallthrough" the decider's parser sees no known
    // verdict → DeciderError → fail-safe discard, which would short-circuit
    // the command arm we want to exercise. So route the decider call to a
    // real "unrelated" and only the picker call (no `tools` key) to the
    // configured reply.
    let picker_calls = Arc::new(AtomicUsize::new(0));
    let ollama = spawn_ollama_decider_unrelated_picker(ollama_reply, picker_calls.clone()).await;
    let asr_url = spawn_asr_stub("did you remember to feed the cat this morning").await;

    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let mut cfg = answering_config(resolver.base_url.clone(), asr_url);
    cfg.skill_picker_enabled = true;
    let state = ServerState::new(cfg).expect("server state");
    state
        .conversation
        .open_follow_up(
            closed_clarification(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;

    let app = router(state.clone());
    let response = app
        .oneshot(multipart_listen_request(
            turn_id,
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

    assert_eq!(
        body["result"]["follow_up"],
        json!("discarded"),
        "cross-talk must be discarded by the command arm when {case}: {body}"
    );
    assert_eq!(
        probe.legacy_plays.load(Ordering::SeqCst),
        0,
        "cross-talk must run nothing ({case}): {body}"
    );
    assert!(
        state.conversation.is_awaiting_follow_up().await,
        "a discard leaves the window open ({case}): {body}"
    );
    assert_eq!(
        picker_calls.load(Ordering::SeqCst),
        1,
        "the discard must come from the REAL picker having been consulted once, \
         not from an earlier short-circuit ({case}): {body}"
    );
}

/// Ollama stub that answers the follow-up DECIDER call with "unrelated" and
/// every other `/api/chat` call (the skill picker, which sends no `tools`
/// and whose prompt is not the decider's) with `picker_reply`. The decider
/// is recognised by its prompt naming the verdict vocabulary.
async fn spawn_ollama_decider_unrelated_picker(
    picker_reply: &'static str,
    picker_calls: Arc<AtomicUsize>,
) -> TestServer {
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let picker_calls = picker_calls.clone();
                async move {
                    let is_decider = body["messages"]
                        .as_array()
                        .map(|m| {
                            m.iter().any(|msg| {
                                msg["content"].as_str().is_some_and(|c| {
                                    c.contains("unrelated — the reply is none of the above")
                                })
                            })
                        })
                        .unwrap_or(false);
                    if !is_decider {
                        picker_calls.fetch_add(1, Ordering::SeqCst);
                    }
                    let content = if is_decider {
                        "unrelated"
                    } else {
                        picker_reply
                    };
                    Json(json!({
                        "message": { "role": "assistant", "content": content },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    spawn_server(app).await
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

/// `.scratch/bbc-resume-after-pause/04`, prod 2026-11-11 16:31:53: a ~1.3 s
/// near-silent capture (41 004-byte WAV) came back as a looping tile list
/// and started Spotify over a BBC programme. An invented transcript takes
/// the `(beep)` path: boop, no routing, listen window ENDED (no re-prompt)
/// so ducked playback resumes.
///
/// Requests carry `capture_ms=4000` exactly as the satellite sends it (its
/// CONFIGURED window-1 cap, `satellite/src/dispatch.py`), so the guard's
/// duration must come from the WAV itself.
const SATELLITE_CAPTURE_MS: &str = "4000";
/// 16 kHz mono s16: 32 000 bytes per second plus the 44-byte header.
const WAV_1S: usize = 44 + 32_000;
const WAV_INCIDENT: usize = 41_004;
const WAV_4S: usize = 44 + 4 * 32_000;

async fn invented_turn(transcript: &'static str, wav: &[u8]) -> (serde_json::Value, bool) {
    let asr_url = spawn_asr_stub(transcript).await;
    let mut config = test_config();
    config.asr_url = asr_url;
    let state = ServerState::new(config).expect("server state");
    let token = state.conversation.start(&state).await;
    let response = router(state.clone())
        .oneshot(multipart_listen_request_bytes(
            "rb-invented",
            wav,
            Some("wakeword"),
            Some(SATELLITE_CAPTURE_MS),
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = result_json(response).await;
    let held = state.conversation.current().await == Some(token);
    (body, held)
}

#[tokio::test]
async fn wakeword_looping_transcript_short_circuits_without_reprompt() {
    let _guard = env_guard();
    let (body, held) = invented_turn(
        "the weeknd, placebo, blur, daily mix, the weeknd, placebo, blur, daily mix, the weeknd,",
        &pcm16k_wav(WAV_INCIDENT),
    )
    .await;
    assert_eq!(body["result"], json!({ "stripped_empty": true }));
    assert!(
        !held,
        "an invented transcript must end the listen window (resume), not re-prompt"
    );
}

#[tokio::test]
async fn wakeword_too_fast_transcript_short_circuits_on_wav_duration() {
    let _guard = env_guard();
    // 12 words, no repeated run.
    const FAST: &str = "play one two three four five six seven eight nine ten eleven";

    // 1.0 s of audio: 12 w/s trips the rate arm even though the satellite's
    // capture_ms says 4000 (which would be 3 w/s).
    let (body, held) = invented_turn(FAST, &pcm16k_wav(WAV_1S)).await;
    assert_eq!(body["result"], json!({ "stripped_empty": true }));
    assert!(!held);

    // 4.0 s of audio: 3 w/s, routed.
    let (body, _) = invented_turn(FAST, &pcm16k_wav(WAV_4S)).await;
    assert_ne!(
        body["result"],
        json!({ "stripped_empty": true }),
        "a plausible rate for the WAV's real length must route"
    );

    // Body that is not a parseable WAV: duration unknown, rate arm skipped.
    let (body, _) = invented_turn(FAST, b"RIFFfakeWAVE").await;
    assert_ne!(
        body["result"],
        json!({ "stripped_empty": true }),
        "an unparseable WAV must skip the rate check"
    );
}

/// `.scratch/archive/boop-then-nothing-listens/01`, prod turn `b4e891f9`: window 1
/// dispatched the bare wake phrase, so the transcript strips to empty and the
/// turn short-circuits to the late-boop. That boop means "go ahead, I'm
/// listening" everywhere else in the system — so the turn must NOT end there.
/// The listen window (and with it the duck) stays HELD and the response tells
/// the satellite to open its after-boop capture window.
#[tokio::test]
async fn wake_phrase_only_transcript_reprompts_and_holds_the_listen_window() {
    let _guard = env_guard();
    // One of the two raw transcripts seen on this path in prod (the other,
    // "hey, jarvis.", needs the fuzzy table `test_config`'s simplified
    // pattern predates — the short-circuit is the same either way).
    let asr_url = spawn_asr_stub("hey jarvis!").await;

    let mut config = test_config();
    config.asr_url = asr_url;

    let state = ServerState::new(config).expect("server state");
    // A live wake turn: `/listening/start` has minted the window token the
    // satellite echoes back, and the duck is held under it.
    let token = state.conversation.start(&state).await;

    let app = router(state.clone());
    let response = app
        .oneshot(multipart_listen_request(
            "rb-reprompt-1",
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
    assert_eq!(body["result"]["stripped_empty"], json!(true));
    assert_eq!(
        body["result"]["expecting_reprompt"],
        json!(true),
        "the boop promises a capture window — the satellite must be told to open one"
    );
    assert_eq!(
        state.conversation.current().await,
        Some(token),
        "the listen window must stay held across the re-prompt, not be completed \
         out from under the boop"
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
        on_dismiss: None,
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

// ── Task 5.1 — answer re-entry, end to end ────────────────────────────────────
//
// The three scenarios task 5.1 asks for that were not already covered by 4.5c's
// expiry test (D2 — silence plays nothing, which
// `a_pick_from_window_that_expires_resolves_nothing_and_plays_nothing` above
// already asserts on a real `PickFrom`):
//
//   1. `answer:<id>` PLAYS THAT CANDIDATE. The load-bearing word is *that*.
//      Group 4 offers the box's own pick FIRST, so a test that answers with the
//      first option cannot tell "played the answer" from "played the pick it was
//      going to play anyway" — the two are the same PID. Every test below
//      answers with the SECOND option, and asserts the PID the resolver was told
//      to play.
//   2. An out-of-set id is DISCARDED: the window stays open, the round is not
//      consumed, and nothing plays.
//   4. A new wake mid-window SUPERSEDES: the window is gone, nothing from it
//      plays, and the new turn runs normally.
//
// These drive the REAL executor over the real router: ASR → follow-up decider →
// `RunAnswer` → `dispatch_to_skill("bbc")` → BBC scoped extraction → the ranked
// on-demand path → the resolver's `/play/chosen`. Nothing about the re-entry is
// stubbed except the two remote services (Ollama, the resolver) and ASR.

/// The two catalogue entries the stubs know about. `p02nrss1` is the sound-alike
/// the box was about to play; `b006qk11` is the one the user actually asks for.
const STUB_CATALOG: &[(&str, &str)] =
    &[("p02nrss1", "More or Less"), ("b006qk11", "Less Ordinary")];

/// What the resolver stub observed, so a test can assert on WHICH candidate was
/// played rather than merely that the turn returned 200. A status code cannot
/// make this distinction: the turn is 200 either way, and both candidates are
/// playable — only the PID on the wire separates "played the answer" from
/// "played the pick".
#[derive(Clone, Default)]
struct ResolverProbe {
    /// Bodies POSTed to `/play/chosen` (the ranked on-demand play). Each is the
    /// serialised candidate, so `["programme_id"]` is the PID actually played.
    play_chosen: Arc<Mutex<Vec<Value>>>,
    /// `name`s POSTed to `/resolve/candidates` — the queries the re-entry made.
    queries: Arc<Mutex<Vec<String>>>,
    /// Calls to the legacy `/play` (live radio, the unranked path).
    legacy_plays: Arc<AtomicUsize>,
}

impl ResolverProbe {
    fn played_pids(&self) -> Vec<String> {
        self.play_chosen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|b| b["programme_id"].as_str().unwrap_or("<none>").to_string())
            .collect()
    }

    fn queries(&self) -> Vec<String> {
        self.queries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// A resolver stub for the answer re-entry.
///
/// It models the one resolver property the re-entry leans on, verified against
/// `resolver/src/mergedSearch.ts`: a search by a candidate's EXACT catalogue
/// title is a token match, so it comes back at score 1.0 with `phonetic: false`
/// — `tier1Search` short-circuits at `best.score >= HIGH_CONFIDENCE` before the
/// phonetic pass runs at all, and `programmesIndexSearch` early-outs at the same
/// gate. That is what lets the re-entry deterministic-clear (task 5.2's note).
async fn spawn_answer_resolver_stub() -> (TestServer, ResolverProbe) {
    spawn_answer_resolver_stub_marking(false).await
}

/// The same stub with the re-search's `phonetic` flag under the test's control.
///
/// `phonetic: true` is the COUNTERFACTUAL — the world in which group 4's claim
/// were false. It exists so the dependency is executable rather than asserted in
/// prose: see `confirming_a_sound_alike_refuses_if_the_re_search_still_reads_phonetic`.
async fn spawn_answer_resolver_stub_marking(phonetic: bool) -> (TestServer, ResolverProbe) {
    let probe = ResolverProbe::default();

    let candidates_probe = probe.clone();
    let play_probe = probe.clone();
    let legacy_probe = probe.clone();

    let router = Router::new()
        .route(
            "/health",
            get(|| async {
                Json(json!({
                    "vpn": { "connected": true, "detected_country": "GB", "last_check": "2026-07-28T12:00:00Z" },
                    "browser": { "running": true }
                }))
            }),
        )
        .route(
            "/resolve/candidates",
            post(move |Json(body): Json<Value>| {
                let probe = candidates_probe.clone();
                async move {
                    let name = body["name"].as_str().unwrap_or_default().to_string();
                    probe
                        .queries
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(name.clone());
                    let key = name.trim().to_lowercase();
                    let candidates: Vec<Value> = STUB_CATALOG
                        .iter()
                        .filter(|(_, title)| title.to_lowercase() == key)
                        .map(|(pid, title)| {
                            json!({
                                "programme_id": pid,
                                "title": title,
                                "href": format!("/sounds/series/{pid}"),
                                "source": "tier1",
                                "score": 1.0,
                                // An exact-title hit is a TOKEN hit — pinned on
                                // the producing side by `mergedSearch.test.ts` →
                                // "an answered candidate re-searched by its exact
                                // title".
                                "phonetic": phonetic,
                            })
                        })
                        .collect();
                    Json(json!({ "query": name, "candidates": candidates }))
                }
            }),
        )
        .route(
            "/play/chosen",
            post(move |Json(body): Json<Value>| {
                let probe = play_probe.clone();
                async move {
                    let title = body["title"].clone();
                    probe
                        .play_chosen
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(body);
                    Json(json!({
                        "state": "playing",
                        "title": title,
                        "source": "tier1",
                        "started_at": "2026-07-28T12:00:00Z"
                    }))
                }
            }),
        )
        .route(
            "/programmes/:programme_id/episodes",
            // The heard-aware answer turn looks the chosen episode up for its
            // resume point. Nothing is part-heard in this stub's world.
            get(|| async {
                Json(json!({
                    "programme_id": "b006qk11",
                    "episodes": [
                        { "episode_pid": "m0001", "title": "Bare minimum", "heard": true },
                        { "episode_pid": "m0002", "title": "Is every card shuffle unique?", "heard": false }
                    ]
                }))
            }),
        )
        .route(
            "/play",
            post(move || {
                let probe = legacy_probe.clone();
                async move {
                    probe.legacy_plays.fetch_add(1, Ordering::SeqCst);
                    Json(json!({ "state": "playing", "title": "BBC Radio 4", "source": "tier1" }))
                }
            }),
        )
        .route(
            "/pause",
            post(|| async { Json(json!({ "state": "paused", "title": "nothing" })) }),
        )
        .route(
            "/output/zone",
            get(|| async { Json(json!({ "active": true, "zone": "kitchen" })) }),
        )
        .route("/state", get(|| async { Json(json!({ "state": "playing" })) }));

    (spawn_server(router).await, probe)
}

/// The marker that identifies the follow-up DECIDER's system prompt: only the
/// closed-clarification branch of `build_decider_prompt` emits the literal
/// `answer:<id>` menu line. Everything else hitting `/api/chat` in these tests is
/// the BBC scoped extraction call.
const DECIDER_PROMPT_MARKER: &str = "answer:<id>";

/// One Ollama stub serving BOTH `/api/chat` consumers a re-entry turn makes, told
/// apart by the request body:
///
/// - the follow-up decider (`pick_skill`) → `decider_verdict` as message content;
/// - the BBC scoped extraction (`chat` with tools) → a `play_audio` tool call.
///
/// The extraction deliberately ECHOES the utterance it was given rather than
/// returning a fixed name. That is what a real scoped extraction does for a bare
/// programme title, and it is load-bearing for the test: with a fixed name the
/// whole chain is insensitive to WHICH candidate `RunAnswer` re-entered with, so
/// scenario 1's central assertion would hold even against an implementation that
/// always re-entered with `candidates[0]`. (Found by mutation, not by inspection —
/// the first version of this stub was exactly that vacuous.)
///
/// The counter of scoped-extraction calls is not incidental either: it is the
/// direct evidence for task 5.2's cost note — answering costs a SECOND scoped-LLM
/// call, because `dispatch_to_skill` re-enters with `Claim::empty()` and the BBC
/// skill's only no-claim path is the scoped `ollama::chat`.
async fn spawn_answer_ollama_stub(decider_verdict: &'static str) -> (TestServer, Arc<AtomicUsize>) {
    let scoped_calls = Arc::new(AtomicUsize::new(0));
    let for_route = scoped_calls.clone();

    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move |Json(payload): Json<Value>| {
                let scoped_calls = for_route.clone();
                async move {
                    let is_decider = payload.to_string().contains(DECIDER_PROMPT_MARKER);
                    if is_decider {
                        return Json(json!({
                            "message": { "role": "assistant", "content": decider_verdict },
                            "done": true,
                            "done_reason": "stop"
                        }));
                    }
                    scoped_calls.fetch_add(1, Ordering::SeqCst);
                    // Echo the utterance the skill was re-entered with.
                    let utterance = payload["messages"]
                        .as_array()
                        .and_then(|msgs| msgs.iter().rev().find(|m| m["role"] == "user"))
                        .and_then(|m| m["content"].as_str())
                        .unwrap_or_default()
                        .to_string();
                    Json(json!({
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "function": {
                                    "name": "play_audio",
                                    "arguments": {
                                        "name": utterance,
                                        "heard_text": utterance
                                    }
                                }
                            }]
                        },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );

    (spawn_server(router).await, scoped_calls)
}

/// Save/restore for the process-global env vars these tests set. Paired with
/// `env_guard()`, which serialises them.
#[derive(Default)]
struct EnvVars {
    prev: Vec<(String, Option<String>)>,
}

impl EnvVars {
    fn set(&mut self, key: &str, value: &str) {
        self.prev.push((key.to_string(), std::env::var(key).ok()));
        std::env::set_var(key, value);
    }
}

impl Drop for EnvVars {
    fn drop(&mut self) {
        for (key, value) in self.prev.drain(..).rev() {
            match value {
                Some(v) => std::env::set_var(&key, v),
                None => std::env::remove_var(&key),
            }
        }
    }
}

/// Config for a turn that must really talk to the resolver: `dry_run` off (it
/// short-circuits every resolver call, including `/play/chosen`, so the play
/// assertions would be vacuous under it) and a live ASR stub.
fn answering_config(
    resolver_url: String,
    asr_url: String,
) -> radiobox_orchestrator::config::Config {
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver_url;
    cfg.asr_url = asr_url;
    // The ranked path is switched on through the process env, exactly as a
    // deployed orchestrator's `Config::from_env` would read it.
    cfg.subsystems.on_demand_ranking =
        radiobox_orchestrator::config::SubsystemConfig::from_env().on_demand_ranking;
    cfg
}

/// **Task 5.1, scenario 1 — `answer:<id>` plays THAT candidate.**
///
/// The answer names `b006qk11` ("Less Ordinary"), which is the SECOND option in
/// the window. The first is `p02nrss1` ("More or Less") — the pick the box was
/// about to play, which group 4 offers at the head of the spoken list. So the
/// two are distinguishable, and the assertion is on the PID the resolver was told
/// to play: exactly one `/play/chosen`, carrying the ANSWER's PID.
///
/// Also pins task 5.2's cost note as measured fact rather than as a claim: the
/// re-entry made a second scoped-LLM call and a second `/resolve/candidates`
/// round trip, and the query it re-searched by is the candidate's LABEL.
#[tokio::test]
async fn answering_a_pick_from_plays_the_named_candidate_not_the_one_the_box_favoured() {
    let _guard = env_guard();
    let (resolver, probe) = spawn_answer_resolver_stub().await;
    let (ollama, scoped_calls) = spawn_answer_ollama_stub("answer:b006qk11").await;
    let asr_url = spawn_asr_stub("less ordinary").await;

    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");

    let state = ServerState::new(answering_config(resolver.base_url.clone(), asr_url))
        .expect("server state");
    state
        .conversation
        .open_follow_up(
            pick_from_clarification(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;

    let app = router(state.clone());
    let response = app
        .oneshot(multipart_listen_request(
            "rb-answer-second",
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
    assert_eq!(body["ok"], json!(true), "body: {body}");

    // THE assertion. Not "a turn succeeded" — WHICH programme was played.
    assert_eq!(
        probe.played_pids(),
        vec!["b006qk11".to_string()],
        "the answer must play the candidate the USER named, exactly once — not the \
         pick the box offered first (p02nrss1): {body}"
    );
    assert_eq!(
        body["result"]["chosen_programme_id"].as_str(),
        Some("b006qk11"),
        "the response envelope must name the answered candidate: {body}"
    );

    // The window resolved: an answered reply closes it (unlike a discard).
    assert!(
        !state.conversation.is_awaiting_follow_up().await,
        "an answered PickFrom must close its window"
    );

    // Task 5.2, measured rather than asserted: re-entry costs one more scoped-LLM
    // call and one more resolver round trip, and it re-searches by the LABEL.
    assert_eq!(
        scoped_calls.load(Ordering::SeqCst),
        1,
        "re-entry is expected to make exactly one further scoped-LLM call"
    );
    assert_eq!(
        probe.queries(),
        vec!["Less Ordinary".to_string()],
        "re-entry re-searches by the candidate's LABEL, not by its id"
    );
}

/// **Task 5.1, scenario 2 — an out-of-set id is discarded.**
///
/// The decider is made to name a candidate that was never offered (the
/// hallucination `classify`'s membership check exists to catch). The window must
/// stay OPEN — a discard does not consume the round — and nothing may play. The
/// skill is never re-entered at all, which the scoped-call counter pins: an
/// out-of-set id must not reach `dispatch_to_skill`.
// spec: content-resolution/an-answer-plays-the-named-candidate-and-an-out-of-set-answer-does-not
#[tokio::test]
async fn an_out_of_set_answer_id_is_discarded_and_plays_nothing() {
    let _guard = env_guard();
    let (resolver, probe) = spawn_answer_resolver_stub().await;
    // `b006qykl` (In Our Time) is a real BBC PID and a plausible-looking answer —
    // it is simply not one of the two this window offered.
    let (ollama, scoped_calls) = spawn_answer_ollama_stub("answer:b006qykl").await;
    let asr_url = spawn_asr_stub("in our time").await;

    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");

    let state = ServerState::new(answering_config(resolver.base_url.clone(), asr_url))
        .expect("server state");
    state
        .conversation
        .open_follow_up(
            pick_from_clarification(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;

    let app = router(state.clone());
    let response = app
        .oneshot(multipart_listen_request(
            "rb-answer-out-of-set",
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

    assert_eq!(
        body["result"]["follow_up"],
        json!("discarded"),
        "an id that was never offered must be discarded, not played: {body}"
    );
    assert_eq!(
        body["result"]["expecting_followup"],
        json!(true),
        "a discard keeps listening for the remaining window: {body}"
    );
    assert!(
        state.conversation.is_awaiting_follow_up().await,
        "a discarded answer must NOT close the window or consume the round"
    );
    assert!(
        probe.played_pids().is_empty(),
        "a hallucinated id played something: {:?}",
        probe.played_pids()
    );
    assert_eq!(
        scoped_calls.load(Ordering::SeqCst),
        0,
        "an out-of-set id must never reach the skill — the membership check is \
         upstream of `dispatch_to_skill`"
    );
}

/// **Task 5.1, scenario 4 — a new wake mid-window supersedes and cancels cleanly.**
///
/// "Cleanly" is three separate facts, and each is asserted:
///
/// 1. the window is GONE the moment the wake lands (`begin_turn` clears
///    `pending`/`deadline`/`phase` in one lock);
/// 2. nothing from the abandoned window ever plays — asserted on the resolver's
///    `/play/chosen`, which is never called at all;
/// 3. the new turn proceeds NORMALLY rather than being poisoned by the stale
///    window: "play radio 4" routes through the BBC regex fast path and plays.
///
/// Plus the race the supersede has to survive in the field: the satellite was
/// already armed for the old window, so a `source=follow_up` capture can arrive
/// AFTER the wake. It must be handled as an ordinary utterance — no follow-up
/// resolution against a window that no longer exists.
#[tokio::test]
async fn a_new_wake_mid_window_supersedes_the_pick_from_and_plays_nothing_from_it() {
    let _guard = env_guard();
    let (resolver, probe) = spawn_answer_resolver_stub().await;
    // An Ollama that would answer the OLD window if it were ever consulted — so a
    // leaked resolution would show up as a `/play/chosen`, not as silence.
    let (ollama, _scoped) = spawn_answer_ollama_stub("answer:b006qk11").await;
    let asr_url = spawn_asr_stub("play radio 4").await;

    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");

    let state = ServerState::new(answering_config(resolver.base_url.clone(), asr_url))
        .expect("server state");
    state
        .conversation
        .open_follow_up(
            pick_from_clarification(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;
    assert!(state.conversation.is_awaiting_follow_up().await);

    // The new wake.
    let start = router(state.clone())
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/listening/start")
                .body(axum::body::Body::empty())
                .expect("listening/start request"),
        )
        .await
        .expect("listening/start response");
    assert_eq!(start.status(), StatusCode::OK);
    assert!(
        !state.conversation.is_awaiting_follow_up().await,
        "a fresh wake must abandon the outstanding PickFrom window"
    );
    assert!(
        state.conversation.pending().await.is_none(),
        "the superseded clarification must be cleared, not merely un-phased"
    );

    // The new turn runs normally.
    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-supersede-wake",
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
    assert_eq!(body["ok"], json!(true), "body: {body}");
    assert_eq!(
        probe.legacy_plays.load(Ordering::SeqCst),
        1,
        "the superseding turn must play its own content: {body}"
    );

    // A capture the satellite had already armed for the OLD window arrives late.
    let late = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-supersede-late",
            "RIFFfakeWAVE",
            Some("follow_up"),
            None,
            None,
            None,
        ))
        .await
        .expect("late listen response");
    let late_body = result_json(late).await;
    assert!(
        late_body["result"]["follow_up"].is_null(),
        "a late follow-up capture resolved against a superseded window: {late_body}"
    );

    // Nothing the abandoned window offered was ever played, on either request.
    assert!(
        probe.played_pids().is_empty(),
        "a superseded PickFrom played one of its candidates: {:?}",
        probe.played_pids()
    );
    let rendered = format!("{body}{late_body}");
    for offered in ["p02nrss1", "b006qk11", "More or Less", "Less Ordinary"] {
        assert!(
            !rendered.contains(offered),
            "a superseded PickFrom echoed an offered candidate ({offered}): {rendered}"
        );
    }
}

/// **Confirming a sound-alike plays it.** The `phonetic` trigger is the whole
/// reason the window exists (design D6), so the case where the user says "yes,
/// that one" to the sound-alike is the load-bearing one, and it is the case with
/// the most machinery stacked against it:
///
/// - `ranking::select` refuses to deterministic-clear a `phonetic: true`
///   candidate at all (task 4.6);
/// - `skills::bbc::may_open_window` refuses a SECOND window on an `is_follow_up`
///   turn (task 4.4).
///
/// Together those mean a re-search that still read `phonetic: true` would REFUSE
/// the confirmation rather than honour it. It does not, because the re-search is
/// by exact title and an exact title is a token hit — pinned at the producer in
/// `resolver/tests/unit/mergedSearch.test.ts`. This asserts the consequence at the
/// consumer: the sound-alike plays, exactly once, on the confirming turn.
#[tokio::test]
async fn confirming_the_phonetic_candidate_plays_it_rather_than_asking_again() {
    let _guard = env_guard();
    let (resolver, probe) = spawn_answer_resolver_stub().await;
    let (ollama, _scoped) = spawn_answer_ollama_stub("answer:p02nrss1").await;
    let asr_url = spawn_asr_stub("more or less").await;

    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");

    let state = ServerState::new(answering_config(resolver.base_url.clone(), asr_url))
        .expect("server state");
    state
        .conversation
        .open_follow_up(
            pick_from_clarification(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;

    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-confirm-phonetic",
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

    assert_eq!(
        probe.played_pids(),
        vec!["p02nrss1".to_string()],
        "confirming the sound-alike must PLAY it: {body}"
    );
    assert!(
        body["result"]["clarify"].is_null(),
        "the confirming turn asked a second question instead of playing: {body}"
    );
    assert!(
        !state.conversation.is_awaiting_follow_up().await,
        "a confirmed answer must not leave (or re-open) a window"
    );
}

/// The counterfactual for the test above, and the reason it is not decoration:
/// if the re-search DID come back `phonetic: true`, confirming a sound-alike
/// would not loop — it would flatly refuse, and the user who just said "yes"
/// would hear "I couldn't find that".
///
/// This asserts that failure explicitly, so the dependency on the resolver's
/// behaviour is executable rather than a sentence in a report. If a future
/// resolver change ever started marking exact-title hits phonetic, THIS test
/// keeps passing and its sibling above fails — which is the right way round: the
/// sibling is the promise, this one is the mechanism.
#[tokio::test]
async fn confirming_a_sound_alike_refuses_if_the_re_search_still_reads_phonetic() {
    let _guard = env_guard();
    let (resolver, probe) = spawn_answer_resolver_stub_marking(true).await;
    let (ollama, _scoped) = spawn_answer_ollama_stub("answer:p02nrss1").await;
    let asr_url = spawn_asr_stub("more or less").await;

    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");

    let state = ServerState::new(answering_config(resolver.base_url.clone(), asr_url))
        .expect("server state");
    state
        .conversation
        .open_follow_up(
            pick_from_clarification(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;

    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-confirm-phonetic-counterfactual",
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
        probe.played_pids().is_empty(),
        "a still-phonetic re-search must not play: {:?}",
        probe.played_pids()
    );
    assert_eq!(
        body["error"]["kind"].as_str(),
        Some("unknown_entity"),
        "a still-phonetic re-search refuses (it cannot ask again on a follow-up \
         turn) — that is exactly why the resolver's exact-title behaviour is \
         load-bearing: {body}"
    );
}

/// **Episode-navigation, task 4.5 — answering the unheard-episode offer plays
/// THAT episode, by pid.**
///
/// The executor's contribution is the thing under test: the candidate the
/// decider chose carries a machine handle (`episode-<programme>-<pid>`) that the
/// spoken label cannot reconstruct, so the executor must hand it to the skill on
/// the context. Without that, the re-entry falls through to a normal scoped
/// extraction of the label and plays the LATEST episode again — the exact bug
/// this window exists to fix. The assertion is therefore on the `episode_pid` on
/// the wire, which is `None` in that failure mode.
#[tokio::test]
async fn answering_the_episode_offer_plays_that_episode_by_pid() {
    let _guard = env_guard();
    let (resolver, probe) = spawn_answer_resolver_stub().await;
    let (ollama, scoped_calls) = spawn_answer_ollama_stub("answer:episode-b006qk11-m0002").await;
    let asr_url = spawn_asr_stub("yes").await;

    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");

    let state = ServerState::new(answering_config(resolver.base_url.clone(), asr_url))
        .expect("server state");
    state
        .conversation
        .open_follow_up(
            episode_offer_clarification(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;

    let app = router(state.clone());
    let response = app
        .oneshot(multipart_listen_request(
            "rb-answer-episode",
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
    assert_eq!(body["ok"], json!(true), "body: {body}");

    let played = probe
        .play_chosen
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    assert_eq!(played.len(), 1, "exactly one play: {played:?}");
    assert_eq!(
        played[0]["episode_pid"].as_str(),
        Some("m0002"),
        "the answer must play the OFFERED episode by pid: {played:?}"
    );
    assert_eq!(played[0]["programme_id"].as_str(), Some("b006qk11"));

    // The episode answer is resolved from the candidate id alone — no second
    // scoped extraction, and no re-search by the label.
    assert_eq!(scoped_calls.load(Ordering::SeqCst), 0);
    assert!(probe.queries().is_empty(), "queries: {:?}", probe.queries());
    assert!(
        !state.conversation.is_awaiting_follow_up().await,
        "an answered window must close"
    );
}

/// The unheard-episode window as `skills::bbc` mints it: one episode candidate
/// whose id carries the programme and the pid.
fn episode_offer_clarification() -> Clarification {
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
        on_dismiss: None,
    }
}

// ---------------------------------------------------------------------------
// `.scratch/bbc-resume-after-pause/03` — an answer to an OPEN prompt.
//
// Rule 1: in an open (`RepeatThat`) window, a reply the picker routes to the
// skill that asked — but which that skill cannot use as a bare command — is
// the ANSWER: it re-enters `pending.skill` framed as its request ("play
// <reply>" for bbc). Rule 2: a reply the box acted on (answered, or
// confidently routed) that then fails speaks "Sorry, I couldn't find that.";
// a reply the box cannot place stays a silent discard with the window held.
// ---------------------------------------------------------------------------

/// The BBC clarify-on-failure prompt, exactly as `bbc_clarify_outcome` builds it.
fn bbc_open_prompt() -> Clarification {
    Clarification {
        skill: "bbc".to_string(),
        kind: ClarificationKind::RepeatThat,
        candidates: Vec::new(),
        original_query: "play".to_string(),
        prompt_spoken: "I didn't find that BBC content. What would you like to play?".to_string(),
        rounds_used: 0,
        on_dismiss: None,
    }
}

/// What the open-prompt resolver stub saw: every `/play` body.
#[derive(Clone, Default)]
struct PlayProbe {
    plays: Arc<Mutex<Vec<Value>>>,
}

impl PlayProbe {
    fn names(&self) -> Vec<String> {
        self.plays
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|b| b["name"].as_str().unwrap_or("<none>").to_string())
            .collect()
    }
}

/// Resolver stub whose `/play` answers with CONTRACT bodies (never hand-typed):
/// `play/tier1` on success, or `errors/unknown_entity` as a 404 when `found`
/// is false. Records every `/play` request body.
async fn spawn_contract_play_resolver(found: bool) -> (TestServer, PlayProbe) {
    use radiobox_orchestrator::resolve::contracts::contract;
    let probe = PlayProbe::default();
    let play_probe = probe.clone();
    let router = Router::new()
        .route(
            "/play",
            post(move |Json(body): Json<Value>| {
                let probe = play_probe.clone();
                async move {
                    probe
                        .plays
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(body);
                    if found {
                        (StatusCode::OK, Json(contract("play/tier1")))
                    } else {
                        (
                            StatusCode::NOT_FOUND,
                            Json(contract("errors/unknown_entity")),
                        )
                    }
                }
            }),
        )
        .route("/state", get(|| async { Json(contract("state/idle")) }));
    (spawn_server(router).await, probe)
}

/// One Ollama stub for every LLM call an open-prompt reply can make, told
/// apart by request shape:
///
/// - follow-up decider (no `tools`, prompt carries the verdict menu) →
///   `unrelated` (the incident's verdict);
/// - skill picker (no `tools`) → `weather` for a weather utterance, an
///   invalid token for the cross-talk line (picker unsure), else `bbc`;
/// - scoped extraction (`tools`) → a `play_audio` tool when the utterance
///   starts with "play " (models the incident: a verb-less programme name
///   extracts no tool) or names "quizzical" (a bare name the model DOES
///   extract), `weather_query` for weather, else prose with no tool call.
async fn spawn_open_prompt_ollama() -> TestServer {
    fn user_text(body: &Value) -> String {
        body["messages"]
            .as_array()
            .and_then(|msgs| msgs.iter().rev().find(|m| m["role"] == "user"))
            .and_then(|m| m["content"].as_str())
            .unwrap_or_default()
            .to_string()
    }
    let reply = |content: &str| {
        Json(json!({
            "message": { "role": "assistant", "content": content },
            "done": true,
            "done_reason": "stop"
        }))
    };
    let tool = |name: &str, args: Value| {
        Json(json!({
            "message": {
                "role": "assistant",
                "tool_calls": [{ "function": { "name": name, "arguments": args } }]
            },
            "done": true,
            "done_reason": "stop"
        }))
    };
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| async move {
                let text = user_text(&body);
                let lower = text.to_lowercase();
                if body.get("tools").is_some() {
                    if lower.contains("mumble") {
                        return reply("I'm not sure what you mean.");
                    }
                    if lower.contains("quizzical") {
                        // A bare name the model DOES extract on the first pass.
                        let name = lower.strip_prefix("play ").unwrap_or(&lower);
                        return tool(
                            "play_audio",
                            json!({ "name": name.trim_end_matches('.'), "heard_text": text }),
                        );
                    }
                    if let Some(name) = lower.strip_prefix("play ") {
                        return tool(
                            "play_audio",
                            json!({ "name": name.trim_end_matches('.'), "heard_text": text }),
                        );
                    }
                    if lower.contains("weather") {
                        return tool(
                            "weather_query",
                            json!({ "horizon": "today", "heard_text": text }),
                        );
                    }
                    return reply("I'm not sure what you mean.");
                }
                let is_decider = body
                    .to_string()
                    .contains("unrelated — the reply is none of the above");
                if is_decider {
                    reply("unrelated")
                } else if lower.contains("weather") {
                    reply("weather")
                } else if lower.contains("cat") {
                    reply("not_a_skill")
                } else {
                    reply("bbc")
                }
            }),
        );
    spawn_server(app).await
}

/// Drive one `source=follow_up` reply into an open BBC prompt. Returns the
/// response body, the state, the resolver probe and every spoken TTS text.
async fn answer_open_prompt(
    transcript: &'static str,
    found: bool,
) -> (Value, Arc<ServerState>, PlayProbe, Vec<String>) {
    let (resolver, probe) = spawn_contract_play_resolver(found).await;
    let ollama = spawn_open_prompt_ollama().await;
    let (piper, spoken) = spawn_piper_capturing_text().await;
    let asr_url = spawn_asr_stub(transcript).await;

    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    env.set("RADIOBOX_WEATHER_NOW_HHMM", "12:00");

    let mut cfg = answering_config(resolver.base_url.clone(), asr_url);
    cfg.skill_picker_enabled = true;
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    cfg.subsystems.open_meteo_base_url = "http://127.0.0.1:1".to_string();
    let state = ServerState::new(cfg).expect("server state");
    state
        .conversation
        .open_follow_up(
            bbc_open_prompt(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;

    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-fu-open-prompt",
            "RIFFfakeWAVE",
            Some("follow_up"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    let body = result_json(response).await;
    let texts = spoken.lock().unwrap_or_else(|e| e.into_inner()).clone();
    (body, state, probe, texts)
}

/// THE incident: "What would you like to play?" → "From Our Own
/// Correspondent." The picker routes it to bbc, bbc's scoped extraction finds
/// no tool in a verb-less name — and the reply used to be silently dropped.
/// It is the answer: bbc plays it as "play from our own correspondent".
#[tokio::test]
async fn an_open_prompt_answer_re_enters_the_asking_skill_as_its_request() {
    let _guard = env_guard();
    let (body, state, probe, _spoken) =
        answer_open_prompt("from our own correspondent.", true).await;

    assert_ne!(
        body["result"]["follow_up"],
        json!("discarded"),
        "body: {body}"
    );
    assert_eq!(
        probe.names(),
        vec!["from our own correspondent".to_string()],
        "the answer must reach the resolver as bbc's play request, once: {body}"
    );
    assert!(
        !state.conversation.is_awaiting_follow_up().await,
        "an answered open prompt closes its window"
    );
}

/// The same answer spoken as a full command runs through the command arm.
#[tokio::test]
async fn an_open_prompt_full_play_command_still_plays() {
    let _guard = env_guard();
    let (body, state, probe, _spoken) =
        answer_open_prompt("play from our own correspondent", true).await;
    assert_eq!(
        probe.names(),
        vec!["from our own correspondent".to_string()],
        "body: {body}"
    );
    assert!(!state.conversation.is_awaiting_follow_up().await);
}

/// A full command for ANOTHER skill still goes to that skill, not to bbc.
#[tokio::test]
async fn an_open_prompt_command_for_another_skill_goes_to_that_skill() {
    let _guard = env_guard();
    let (body, state, probe, _spoken) = answer_open_prompt("what's the weather", true).await;
    assert_eq!(body["tool"], json!("weather_query"), "body: {body}");
    assert!(
        probe.names().is_empty(),
        "bbc must not be re-entered: {body}"
    );
    assert!(!state.conversation.is_awaiting_follow_up().await);
}

/// A real command ("what's the weather") spoken into a yes/no offer, which
/// the decider labels `unrelated`, still goes through the class-2 routing
/// guardrail (the picker routes it to weather) and runs as a new turn of
/// the same conversation; the window closes.
// spec: continued-conversation/a-real-command-the-classifier-mislabels-as-unrelated-still-runs
#[tokio::test]
async fn a_weather_command_the_decider_calls_unrelated_runs_from_a_yes_no_offer() {
    let _guard = env_guard();
    let (resolver, probe) = spawn_contract_play_resolver(true).await;
    let ollama = spawn_open_prompt_ollama().await;
    let asr_url = spawn_asr_stub("what's the weather").await;
    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    env.set("RADIOBOX_WEATHER_NOW_HHMM", "12:00");

    let mut cfg = answering_config(resolver.base_url.clone(), asr_url);
    cfg.skill_picker_enabled = true;
    cfg.subsystems.open_meteo_base_url = "http://127.0.0.1:1".to_string();
    let state = ServerState::new(cfg).expect("server state");
    state.conversation.begin_turn().await;
    let session_before = state.conversation.session_id().await;
    let epoch_before = state.conversation.epoch().await;
    state
        .conversation
        .open_follow_up(
            episode_offer_clarification(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;

    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-fu-weather-offer",
            "RIFFfakeWAVE",
            Some("follow_up"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    let body = result_json(response).await;

    assert_ne!(body["result"]["follow_up"], json!("discarded"), "body: {body}");
    assert_eq!(
        body["tool"],
        json!("weather_query"),
        "the picker routed it to weather: {body}"
    );
    assert!(probe.names().is_empty(), "the offer is not taken: {body}");
    assert_eq!(state.conversation.session_id().await, session_before);
    assert!(
        state.conversation.epoch().await > epoch_before,
        "runs as a new turn: {body}"
    );
    assert!(!state.conversation.is_awaiting_follow_up().await);
}

/// Rule 2: an answer that then fails speaks, and the window closes. The
/// resolver's 404 is voiced by bbc itself (its unknown-entity wording), so
/// the turn speaks exactly once rather than twice.
#[tokio::test]
async fn an_open_prompt_answer_that_is_not_found_speaks_and_closes() {
    let _guard = env_guard();
    let (body, state, probe, spoken) = answer_open_prompt("the zorblax hour.", false).await;
    assert_eq!(
        probe.names(),
        vec!["the zorblax hour".to_string()],
        "body: {body}"
    );
    assert_eq!(
        spoken.len(),
        1,
        "the failure is voiced exactly once: {spoken:?} {body}"
    );
    assert!(
        !state.conversation.is_awaiting_follow_up().await,
        "a failed answer still resolves (closes) the window"
    );
}

/// A bare answer the FIRST pass already extracts and sends to the resolver
/// is not re-entered when it then fails: that failure was real (not found),
/// bbc voiced it, and a second "play <reply>" pass would hit the resolver
/// and speak again. Exactly one `/play`, exactly one spoken failure.
#[tokio::test]
async fn an_open_prompt_answer_extracted_first_time_that_is_not_found_is_not_retried() {
    let _guard = env_guard();
    let (body, state, probe, spoken) = answer_open_prompt("the quizzical hour.", false).await;
    assert_eq!(
        probe.names(),
        vec!["the quizzical hour".to_string()],
        "one resolver call, not a re-entry retry: {body}"
    );
    assert_eq!(
        spoken.len(),
        1,
        "the failure is voiced exactly once: {spoken:?} {body}"
    );
    assert!(!state.conversation.is_awaiting_follow_up().await);
}

/// Rule 2 when nothing usable comes out of the answer at all (re-entered
/// as "play mumble mumble", bbc still extracts no tool): the box acted on the
/// reply, so it says so rather than going quiet, and the window closes.
#[tokio::test]
async fn an_open_prompt_answer_with_no_usable_request_says_sorry() {
    let _guard = env_guard();
    let (body, state, probe, spoken) = answer_open_prompt("mumble mumble.", true).await;
    assert!(probe.names().is_empty(), "nothing to play: {body}");
    assert_eq!(
        spoken,
        vec!["Sorry, I couldn't find that.".to_string()],
        "body: {body}"
    );
    assert_ne!(
        body["result"]["follow_up"],
        json!("discarded"),
        "body: {body}"
    );
    assert!(!state.conversation.is_awaiting_follow_up().await);
}

/// The open-mic guardrail stays: a reply the picker cannot place is a silent
/// discard and the window is held — even on an open prompt.
// spec: continued-conversation/a-command-that-cannot-be-confidently-routed-is-dropped-not-guessed
// spec: continued-conversation/out-of-context-cross-talk-is-discarded
#[tokio::test]
async fn open_prompt_cross_talk_the_picker_cannot_place_is_a_silent_discard() {
    let _guard = env_guard();
    let (body, state, probe, spoken) =
        answer_open_prompt("did you remember to feed the cat", true).await;
    assert_eq!(
        body["result"]["follow_up"],
        json!("discarded"),
        "body: {body}"
    );
    assert!(probe.names().is_empty(), "cross-talk plays nothing: {body}");
    assert!(spoken.is_empty(), "cross-talk is never voiced: {spoken:?}");
    assert!(
        state.conversation.is_awaiting_follow_up().await,
        "window held"
    );
}

/// Pre-checks are unchanged on an open prompt: "stop" and "no thanks" never
/// re-enter bbc.
// spec: continued-conversation/an-explicit-dismissal-closes-the-window
#[tokio::test]
async fn open_prompt_stop_and_dismissal_are_unchanged() {
    for (reply, label) in [("stop", "stopped"), ("no thanks", "dismissed")] {
        let _guard = env_guard();
        let (body, state, probe, _spoken) = answer_open_prompt(reply, true).await;
        assert_eq!(body["result"]["follow_up"], json!(label), "{reply}: {body}");
        assert!(probe.names().is_empty(), "{reply} must not play: {body}");
        assert!(!state.conversation.is_awaiting_follow_up().await);
    }
}

/// Closed prompts get NO rule-1 re-entry: a bare reply that is not an offered
/// candidate, routed to bbc and extracting no tool, is never replayed as
/// "play <reply>". The box did place it (the picker routed it), so rule 2
/// voices the failure and the window closes.
#[tokio::test]
async fn closed_prompt_reply_routed_to_bbc_without_a_tool_is_not_re_entered() {
    for pending in [closed_clarification(), pick_from_clarification()] {
        let _guard = env_guard();
        let (resolver, probe) = spawn_contract_play_resolver(true).await;
        let ollama = spawn_open_prompt_ollama().await;
        let (piper, spoken) = spawn_piper_capturing_text().await;
        let asr_url = spawn_asr_stub("from our own correspondent.").await;
        let mut env = EnvVars::default();
        env.set("OLLAMA_BASE_URL", &ollama.base_url);
        let mut cfg = answering_config(resolver.base_url.clone(), asr_url);
        cfg.skill_picker_enabled = true;
        cfg.tts_enabled = true;
        cfg.tts_url = piper.base_url.clone();
        let state = ServerState::new(cfg).expect("server state");
        let kind = pending.kind;
        state
            .conversation
            .open_follow_up(pending, Instant::now() + Duration::from_secs(30), 0)
            .await;
        let response = router(state.clone())
            .oneshot(multipart_listen_request(
                "rb-fu-closed",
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
            probe.names().is_empty(),
            "{kind:?}: closed prompt must not re-enter: {body}"
        );
        let spoken = spoken.lock().unwrap_or_else(|e| e.into_inner()).clone();
        assert_eq!(
            spoken,
            vec!["Sorry, I couldn't find that.".to_string()],
            "{kind:?}: {body}"
        );
        assert!(
            !state.conversation.is_awaiting_follow_up().await,
            "{kind:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// speech-understanding: a reply to an outstanding clarification is understood
// as a command (bare reply → implied action; complete command → run as is),
// and a wake-phrase-only capture short-circuits to the late-boop.
// ---------------------------------------------------------------------------

/// "Which station?" — closed, as a skill opens it after an ambiguous request.
fn which_station_clarification() -> Clarification {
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

/// Resolver stub whose `/play` answers with the `play/live-radio` contract
/// body and records every `/play` request body.
async fn spawn_live_play_resolver() -> (TestServer, PlayProbe) {
    use radiobox_orchestrator::resolve::contracts::contract;
    let probe = PlayProbe::default();
    let play_probe = probe.clone();
    let router = Router::new()
        .route(
            "/play",
            post(move |Json(body): Json<Value>| {
                let probe = play_probe.clone();
                async move {
                    probe
                        .plays
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(body);
                    (StatusCode::OK, Json(contract("play/live-radio")))
                }
            }),
        )
        .route("/state", get(|| async { Json(contract("state/idle")) }));
    (spawn_server(router).await, probe)
}

// spec: speech-understanding/a-bare-reply-is-understood-as-the-implied-action
#[tokio::test]
async fn a_bare_station_reply_to_which_station_plays_it_in_the_same_conversation() {
    let _guard = env_guard();
    let (resolver, probe) = spawn_live_play_resolver().await;
    let ollama = spawn_open_prompt_ollama().await;
    let asr_url = spawn_asr_stub("Radio 4.").await;
    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let cfg = answering_config(resolver.base_url.clone(), asr_url);
    let state = ServerState::new(cfg).expect("server state");
    // The clarification was asked inside a live conversation.
    state.conversation.begin_turn().await;
    let session_before = state.conversation.session_id().await;
    let epoch_before = state.conversation.epoch().await;
    state
        .conversation
        .open_follow_up(
            which_station_clarification(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;

    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-fu-bare-station",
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

    assert_eq!(body["ok"], json!(true), "body: {body}");
    assert_ne!(body["result"]["follow_up"], json!("discarded"), "body: {body}");
    let plays = probe.plays.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert_eq!(plays.len(), 1, "exactly one play: {plays:?} body: {body}");
    let played = plays[0].to_string().to_lowercase();
    assert!(
        played.contains("radio 4") || played.contains("radio4") || played.contains("bbc_radio_fourfm"),
        "the bare reply must play Radio 4: {played}"
    );
    assert_eq!(
        state.conversation.session_id().await,
        session_before,
        "the reply runs in the SAME conversation (no new session)"
    );
    assert!(
        state.conversation.epoch().await > epoch_before,
        "the reply runs as a new turn of that conversation"
    );
    assert!(!state.conversation.is_awaiting_follow_up().await);
}

/// What the class-3 Ollama stub saw: how often the follow-up decider was
/// asked, and every utterance the bbc scoped extraction was given.
#[derive(Clone, Default)]
struct ClassThreeSeen {
    decider_calls: Arc<AtomicUsize>,
    scoped_utterances: Arc<Mutex<Vec<String>>>,
}

/// Ollama stub for a bare answer to "which station?": the follow-up decider
/// picks the offered `radio4` candidate, and the bbc scoped extraction plays
/// whatever station text it was re-entered with (echoed, so the test can see
/// that the CANDIDATE label, not the raw reply, reached the skill).
async fn spawn_which_station_answer_ollama() -> (TestServer, ClassThreeSeen) {
    let seen = ClassThreeSeen::default();
    let tracked = seen.clone();
    let router = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move |Json(payload): Json<Value>| {
                let seen = tracked.clone();
                async move {
                    if payload.to_string().contains(DECIDER_PROMPT_MARKER) {
                        seen.decider_calls.fetch_add(1, Ordering::SeqCst);
                        return Json(json!({
                            "message": { "role": "assistant", "content": "answer:radio4" },
                            "done": true,
                            "done_reason": "stop"
                        }));
                    }
                    let utterance = payload["messages"]
                        .as_array()
                        .and_then(|msgs| msgs.iter().rev().find(|m| m["role"] == "user"))
                        .and_then(|m| m["content"].as_str())
                        .unwrap_or_default()
                        .to_string();
                    seen.scoped_utterances
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(utterance.clone());
                    Json(json!({
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "function": {
                                    "name": "play_live_radio",
                                    "arguments": { "station": utterance, "heard_text": utterance }
                                }
                            }]
                        },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    (spawn_server(router).await, seen)
}

/// A bare "Radio 4" spoken into an open "which station?" window is resolved
/// against the pending clarification (class 3: the decider picks the offered
/// `radio4` candidate) and re-enters bbc with that candidate's label as a new
/// turn of the SAME conversation (epoch bumped), and Radio 4 plays.
// spec: continued-conversation/an-in-context-fragment-resolves-and-runs
#[tokio::test]
async fn a_bare_radio_4_answer_to_which_station_resolves_against_the_pending_question_and_plays() {
    let _guard = env_guard();
    let (resolver, probe) = spawn_live_play_resolver().await;
    let (ollama, seen) = spawn_which_station_answer_ollama().await;
    let asr_url = spawn_asr_stub("Radio 4.").await;
    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let cfg = answering_config(resolver.base_url.clone(), asr_url);
    let state = ServerState::new(cfg).expect("server state");
    state.conversation.begin_turn().await;
    let session_before = state.conversation.session_id().await;
    let epoch_before = state.conversation.epoch().await;
    state
        .conversation
        .open_follow_up(
            which_station_clarification(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;

    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-fu-which-station-answer",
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

    assert_eq!(body["ok"], json!(true), "body: {body}");
    assert_eq!(body["tool"], json!("play_live_radio"), "body: {body}");
    assert_eq!(
        seen.decider_calls.load(Ordering::SeqCst),
        1,
        "the reply is judged against the pending question: {body}"
    );
    assert_eq!(
        *seen.scoped_utterances.lock().unwrap_or_else(|e| e.into_inner()),
        vec!["Radio 4".to_string()],
        "bbc is re-entered with the chosen candidate, not the raw reply: {body}"
    );
    assert_eq!(
        probe.names(),
        vec!["bbc_radio_fourfm".to_string()],
        "Radio 4 plays, exactly once: {body}"
    );
    assert_eq!(
        state.conversation.session_id().await,
        session_before,
        "the reply runs in the SAME conversation"
    );
    assert!(
        state.conversation.epoch().await > epoch_before,
        "the reply runs as a new turn (bumped epoch)"
    );
    assert!(!state.conversation.is_awaiting_follow_up().await);
}

/// Every scoped `/api/chat` user text the Spotify open-prompt Ollama saw.
type SeenChats = Arc<Mutex<Vec<String>>>;

/// Ollama stub for the Spotify reply: the follow-up decider says `unrelated`
/// (the verdict that used to drop a non-BBC command), the picker answers
/// `spotify`, and the scoped spotify extraction returns `play_spotify`.
async fn spawn_spotify_reply_ollama() -> (TestServer, SeenChats) {
    let seen: SeenChats = Arc::new(Mutex::new(Vec::new()));
    let tracked = seen.clone();
    let reply = |content: &str| {
        Json(json!({
            "message": { "role": "assistant", "content": content },
            "done": true,
            "done_reason": "stop"
        }))
    };
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let tracked = tracked.clone();
                async move {
                    let text = body["messages"]
                        .as_array()
                        .and_then(|m| m.iter().rev().find(|m| m["role"] == "user"))
                        .and_then(|m| m["content"].as_str())
                        .unwrap_or_default()
                        .to_string();
                    if body.get("tools").is_some() {
                        tracked.lock().unwrap_or_else(|e| e.into_inner()).push(text.clone());
                        return Json(json!({
                            "message": {
                                "role": "assistant",
                                "tool_calls": [{ "function": {
                                    "name": "play_spotify",
                                    "arguments": { "artist": "billie eilish", "heard_text": text }
                                } }]
                            },
                            "done": true,
                            "done_reason": "stop"
                        }));
                    }
                    if body
                        .to_string()
                        .contains("unrelated — the reply is none of the above")
                    {
                        reply("unrelated")
                    } else {
                        reply("spotify")
                    }
                }
            }),
        );
    (spawn_server(app).await, seen)
}

/// Kills the spawned `mock-spotify` when the test ends (incl. on panic).
struct MockSpotify(std::process::Child);
impl Drop for MockSpotify {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_mock_spotify() -> (MockSpotify, String) {
    use std::io::{BufRead, BufReader};
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_mock-spotify"))
        .env("MOCK_SPOTIFY_LISTEN", "127.0.0.1:0")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn mock-spotify");
    let stdout = child.stdout.take().expect("mock stdout");
    let mut line = String::new();
    BufReader::new(stdout)
        .read_line(&mut line)
        .expect("read mock addr line");
    (MockSpotify(child), format!("http://{}", line.trim()))
}

// spec: continued-conversation/a-confident-off-topic-command-runs-instead-of-being-dropped
// spec: speech-understanding/a-complete-command-is-understood-even-when-it-does-not-answer-the-question
#[tokio::test]
async fn an_open_prompt_spotify_command_is_run_not_discarded_for_naming_no_bbc_station() {
    use radiobox_orchestrator::spotify::NowPlaying;
    let _guard = env_guard();
    let (_mock, spotify_base) = spawn_mock_spotify();
    let (resolver, probe) = spawn_contract_play_resolver(true).await;
    let (ollama, seen) = spawn_spotify_reply_ollama().await;
    let asr_url = spawn_asr_stub("play Billie Eilish on Spotify").await;
    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let dir = tempfile::TempDir::new().expect("tempdir");
    let token_path = dir.path().join("spotify-token.json");
    std::fs::write(
        &token_path,
        json!({
            "refresh_token": "dummy-refresh-token",
            "client_id": "dummy-client-id",
            "obtained_at": 0,
            "scopes": "user-read-playback-state user-modify-playback-state user-read-currently-playing",
        })
        .to_string(),
    )
    .expect("write token");
    let mut cfg = answering_config(resolver.base_url.clone(), asr_url);
    cfg.skill_picker_enabled = true;
    cfg.spotify_token_path = token_path;
    cfg.subsystems.spotify_accounts_base = spotify_base.clone();
    cfg.subsystems.spotify_api_base = spotify_base;
    let state = ServerState::new(cfg).expect("server state");
    state
        .conversation
        .open_follow_up(
            bbc_open_prompt(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;
    let epoch_before = state.conversation.epoch().await;

    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-fu-open-spotify",
            "RIFFfakeWAVE",
            Some("follow_up"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    let body = result_json(response).await;

    assert_eq!(body["ok"], json!(true), "body: {body}");
    assert_ne!(body["result"]["follow_up"], json!("discarded"), "body: {body}");
    assert_eq!(body["tool"], json!("play_spotify"), "body: {body}");
    assert_eq!(
        seen.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        vec!["play billie eilish on spotify".to_string()],
        "spotify extracts from the complete command (normalised), not a bbc rewrite"
    );
    assert!(
        probe.names().is_empty(),
        "the command is not forced into bbc: {body}"
    );
    match state
        .spotify_client
        .currently_playing()
        .await
        .expect("currently-playing")
    {
        NowPlaying::Playing { .. } => {}
        NowPlaying::Idle => panic!("the Spotify command must have played: {body}"),
    }
    assert!(
        state.conversation.epoch().await > epoch_before,
        "the command runs as a new turn: {body}"
    );
    assert!(
        state.conversation.pending().await.is_none(),
        "the outstanding clarification is superseded: {body}"
    );
    assert!(!state.conversation.is_awaiting_follow_up().await);
}

/// Ollama stub that counts every `/api/chat` call.
async fn spawn_counting_ollama() -> (TestServer, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let tracked = calls.clone();
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
        )
        .route(
            "/api/chat",
            post(move || {
                let tracked = tracked.clone();
                async move {
                    tracked.fetch_add(1, Ordering::SeqCst);
                    Json(json!({
                        "message": { "role": "assistant", "content": "bbc" },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
    (spawn_server(app).await, calls)
}

/// In-memory log sink for a thread-scoped subscriber.
#[derive(Clone, Default)]
struct LogCapture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogCapture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogCapture {
    type Writer = LogCapture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

// spec: speech-understanding/captured-wake-phrase-only-wav-short-circuits-to-late-boop
#[tokio::test]
async fn a_wake_phrase_only_capture_boops_skips_llm_and_ack_holds_window_and_logs() {
    let _guard = env_guard();
    let logs = LogCapture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    // Thread-scoped: the current-thread test runtime runs the whole turn here.
    let _sub = tracing::subscriber::set_default(subscriber);

    use radiobox_orchestrator::conversation::PlaybackIntent;
    use radiobox_orchestrator::resolve::contracts::contract;
    use radiobox_orchestrator::spotify::Provider;

    let (satellite, canned) = spawn_canned_satellite().await;
    let (ollama, llm_calls) = spawn_counting_ollama().await;
    let asr_url = spawn_asr_stub("hey jarvis").await;
    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    // Resolver stub counting `/unpause` — the duck's restore.
    let unpauses = Arc::new(AtomicUsize::new(0));
    let unpause_tracked = unpauses.clone();
    let resolver = spawn_server(Router::new().route(
        "/unpause",
        post(move || {
            let tracked = unpause_tracked.clone();
            async move {
                tracked.fetch_add(1, Ordering::SeqCst);
                Json(contract("unpause/playing"))
            }
        }),
    ))
    .await;

    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.skill_picker_enabled = true;
    cfg.satellite_url = satellite.base_url.clone();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.asr_url = asr_url;
    let state = ServerState::new(cfg).expect("server state");
    // BBC was playing when the wake fired: the listen window ducks it.
    state.conversation.note_provider_playing(Provider::Bbc).await;
    let token = state.conversation.start(&state).await;
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { token: t, .. } if t == token
    ));

    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-wake-only-boop",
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

    assert_eq!(body["ok"], json!(true), "body: {body}");
    assert_eq!(body["result"]["stripped_empty"], json!(true), "body: {body}");
    assert_eq!(body["result"]["expecting_reprompt"], json!(true), "body: {body}");
    let calls = canned.lock().expect("canned calls lock");
    assert_eq!(
        calls.play_canned,
        vec!["boop".to_string()],
        "exactly the late-boop, and no post-capture canned ack"
    );
    drop(calls);
    assert_eq!(llm_calls.load(Ordering::SeqCst), 0, "the LLM must not be invoked");
    assert_eq!(
        state.conversation.current().await,
        Some(token),
        "the listen window is held for the after-boop capture"
    );
    assert!(
        matches!(
            state.conversation.intent().await,
            PlaybackIntent::ListenDucked { token: t, .. } if t == token
        ),
        "the duck is held across the after-boop capture"
    );
    assert_eq!(unpauses.load(Ordering::SeqCst), 0, "no restore before the window ends");

    // The after-boop window ends (the satellite times out and cancels it):
    // the duck is restored then.
    let cancel = axum::http::Request::builder()
        .method("POST")
        .uri("/listening/cancel")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(format!(r#"{{"token":{token}}}"#)))
        .expect("cancel request");
    let cancel_resp = router(state.clone())
        .oneshot(cancel)
        .await
        .expect("listening/cancel");
    assert_eq!(cancel_resp.status(), StatusCode::OK);
    assert_eq!(unpauses.load(Ordering::SeqCst), 1, "the duck is restored when the window ends");
    assert_eq!(state.conversation.intent().await, PlaybackIntent::Playing);
    assert_eq!(state.conversation.current().await, None);
    let text =String::from_utf8_lossy(&logs.0.lock().unwrap_or_else(|e| e.into_inner())).to_string();
    assert!(
        text.lines()
            .any(|l| l.contains(" INFO ") && l.contains("wake.stripped_empty:")),
        "wake.stripped_empty must be logged at INFO: {text}"
    );
}

/// `content-resolution` — an answer re-enters the originating skill on a NEW
/// epoch of the same conversation and plays the named candidate (the second
/// option, so it cannot be confused with the box's own pick). The out-of-set
/// half of the scenario is `an_out_of_set_answer_id_is_discarded_and_plays_nothing`.
// spec: content-resolution/an-answer-plays-the-named-candidate-and-an-out-of-set-answer-does-not
#[tokio::test]
async fn an_answer_re_enters_the_skill_on_a_new_epoch_and_plays_the_named_candidate() {
    let _guard = env_guard();
    let (resolver, probe) = spawn_answer_resolver_stub().await;
    let (ollama, scoped_calls) = spawn_answer_ollama_stub("answer:b006qk11").await;
    let asr_url = spawn_asr_stub("less ordinary").await;

    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");

    let state = ServerState::new(answering_config(resolver.base_url.clone(), asr_url))
        .expect("server state");
    state.conversation.begin_turn().await;
    let session_before = state.conversation.session_id().await;
    let epoch_before = state.conversation.epoch().await;
    state
        .conversation
        .open_follow_up(
            pick_from_clarification(),
            Instant::now() + Duration::from_secs(30),
            0,
        )
        .await;

    let response = router(state.clone())
        .oneshot(multipart_listen_request(
            "rb-answer-new-epoch",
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
    assert_eq!(body["ok"], json!(true), "body: {body}");

    assert!(
        state.conversation.epoch().await > epoch_before,
        "the answer must run as a NEW turn (epoch++) of the conversation: {body}"
    );
    assert_eq!(
        state.conversation.session_id().await,
        session_before,
        "the answer runs in the same conversation, not a new session"
    );
    assert_eq!(
        scoped_calls.load(Ordering::SeqCst),
        1,
        "the originating skill must be re-entered (one scoped call)"
    );
    assert_eq!(
        probe.played_pids(),
        vec!["b006qk11".to_string()],
        "the answer must play exactly the candidate the user named: {body}"
    );
}

/// `content-resolution` — silence plays nothing. In production a PickFrom
/// window that hears no reply never dispatches a `/listen`: on its deadline the
/// satellite POSTs `/listening/cancel` with the listen token that opened the
/// window (`satellite/src/windows.py`, `follow_up.timeout`). That cancel is the
/// whole of the turn's ending, so the test drives exactly it.
///
/// Nothing plays: no `/play/chosen`, no legacy `/play`, no `/resolve/candidates`
/// re-search, and the skill is never re-entered. The turn ends as an unfulfilled
/// request: the cancel is accepted, the listen window is released, the window
/// is closed with its clarification discarded unanswered, and no new turn
/// (epoch) ran to play a best guess in its place.
// spec: content-resolution/silence-plays-nothing
#[tokio::test]
async fn a_pick_from_window_closed_on_its_deadline_plays_nothing_and_ends_unfulfilled() {
    let _guard = env_guard();
    let (resolver, probe) = spawn_answer_resolver_stub().await;
    let (ollama, scoped_calls) = spawn_answer_ollama_stub("answer:p02nrss1").await;
    let asr_url = spawn_asr_stub("unused").await;

    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    env.set("RADIOBOX_ON_DEMAND_RANKING", "on");

    let state = ServerState::new(answering_config(resolver.base_url.clone(), asr_url))
        .expect("server state");
    let token = state.conversation.start(&state).await;
    state.conversation.begin_turn().await;
    let session_before = state.conversation.session_id().await;
    let epoch_before = state.conversation.epoch().await;
    // The window's deadline has already passed: no reply resolved within it.
    state
        .conversation
        .open_follow_up(
            pick_from_clarification(),
            Instant::now() - Duration::from_millis(1),
            0,
        )
        .await;
    assert!(state.conversation.pending().await.is_some());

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

    assert!(
        probe.played_pids().is_empty(),
        "silence played a candidate via /play/chosen: {:?}",
        probe.played_pids()
    );
    assert_eq!(
        probe.legacy_plays.load(Ordering::SeqCst),
        0,
        "silence called the legacy /play endpoint"
    );
    assert!(
        probe.queries().is_empty(),
        "silence re-searched a candidate (a best guess in the making): {:?}",
        probe.queries()
    );
    assert_eq!(
        scoped_calls.load(Ordering::SeqCst),
        0,
        "silence must not re-enter the skill"
    );

    assert_eq!(
        state.conversation.current().await,
        None,
        "the deadline ends the listen window"
    );
    assert!(
        !state.conversation.is_awaiting_follow_up().await,
        "the clarification window must be closed by its deadline"
    );
    assert!(
        state.conversation.pending().await.is_none(),
        "the unanswered clarification must be discarded, not left to resolve later"
    );
    assert_eq!(
        state.conversation.epoch().await,
        epoch_before,
        "no new turn may run in place of the missing reply (a played best guess)"
    );
    assert_eq!(state.conversation.session_id().await, session_before);
}

/// Two consecutive recoverable failures, both driven through `/listen`: the
/// wake turn's unusable request opens bbc's clarify window (the first
/// failure re-prompts), and the follow-up reply that ALSO extracts nothing
/// returns the terminal failure ("Sorry, I couldn't find that.") instead of
/// asking again — no third window, nothing played.
// spec: continued-conversation/a-second-consecutive-failure-does-not-re-prompt
#[tokio::test]
async fn a_second_consecutive_failure_does_not_re_prompt() {
    let _guard = env_guard();
    let (resolver, probe) = spawn_contract_play_resolver(true).await;
    let ollama = spawn_open_prompt_ollama().await;
    let (piper, spoken) = spawn_piper_capturing_text().await;
    let asr_url = spawn_asr_stub("mumble mumble.").await;
    let mut env = EnvVars::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    let mut cfg = answering_config(resolver.base_url.clone(), asr_url);
    cfg.skill_picker_enabled = true;
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");

    // Turn 1 (wake): recoverable failure → clarify, window opens.
    let first = result_json(
        router(state.clone())
            .oneshot(multipart_listen_request(
                "rb-fu-fail-1",
                "RIFFfakeWAVE",
                None,
                None,
                None,
                None,
            ))
            .await
            .expect("first listen response"),
    )
    .await;
    assert!(
        state.conversation.is_awaiting_follow_up().await,
        "the original failure opens a follow-up window: {first}"
    );
    let after_first = spoken.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert_eq!(
        after_first,
        vec!["I didn't find that BBC content. What would you like to play?".to_string()],
        "the first failure re-prompts: {first}"
    );

    // Turn 2 (follow-up reply): fails recoverably again → terminal failure.
    let second = result_json(
        router(state.clone())
            .oneshot(multipart_listen_request(
                "rb-fu-fail-2",
                "RIFFfakeWAVE",
                Some("follow_up"),
                None,
                None,
                None,
            ))
            .await
            .expect("second listen response"),
    )
    .await;
    let all = spoken.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert_eq!(
        all[after_first.len()..].to_vec(),
        vec!["Sorry, I couldn't find that.".to_string()],
        "the second failure speaks the terminal failure, not a re-prompt: {second}"
    );
    assert!(
        !state.conversation.is_awaiting_follow_up().await,
        "no third window after a second consecutive failure: {second}"
    );
    assert!(probe.names().is_empty(), "nothing played: {second}");
}
