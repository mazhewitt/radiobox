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
// spec: speech-understanding/a-bare-thank-you-is-silent-and-error-free
#[test]
fn courtesy_wakeword_turn_is_silent_and_stamps_outcome_courtesy() {
    let _guard = env_guard();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    // Nothing is listening here: if the turn reached the LLM aggregator at
    // all, it would fail and speak the no-route teaching backstop through Piper.
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (asr_url, piper, piper_calls) = rt.block_on(async {
        // The plain (un-addressed) courtesy phrase. The addressed form
        // "Thank you, jarvis." is covered by
        // `courtesy_addressed_to_the_wake_name_beats_the_wake_only_reprompt`
        // below: it strips to empty as a wake-only utterance, so the
        // courtesy check has to win BEFORE the reprompt short-circuit.
        let asr_url = spawn_asr_stub("Thank you.").await;
        let (piper, calls) = spawn_piper_capturing_text().await;
        (asr_url, piper, calls)
    });

    let mut cfg = test_config();
    cfg.asr_url = asr_url;
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    // Well above the no-route threshold: a confident wake would otherwise
    // be exactly the case that DOES speak the teaching backstop.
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

/// "Thank you, jarvis." on the wakeword source: `wake_phrase`'s wake-only
/// rule strips it to empty (a short utterance ending in a j-word is how
/// Whisper renders "hey jarvis"), which used to buy the user a late boop
/// and a second listen window after a sign-off
/// (`.scratch/archive/courtesy-wake-only-strip/01-...`). The courtesy check now
/// runs first: silent, terminal, `outcome=courtesy`, no reprompt.
#[test]
fn courtesy_addressed_to_the_wake_name_beats_the_wake_only_reprompt() {
    let _guard = env_guard();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (asr_url, piper, piper_calls) = rt.block_on(async {
        let asr_url = spawn_asr_stub("Thank you, jarvis.").await;
        let (piper, calls) = spawn_piper_capturing_text().await;
        (asr_url, piper, calls)
    });

    let mut cfg = test_config();
    cfg.asr_url = asr_url;
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    cfg.no_route_wake_confidence = 0.80;

    let app = router(ServerState::new(cfg).expect("server state"));
    test_capture_start();
    let response = rt.block_on(async {
        app.oneshot(multipart_listen_request(
            "rb-courtesy-3",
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
        "an addressed courtesy phrase must terminate on the courtesy claim: {json}"
    );
    assert!(
        json["result"].get("expecting_reprompt").is_none(),
        "a sign-off must not re-prompt: {json}"
    );
    assert!(
        json["result"].get("stripped_empty").is_none(),
        "the turn must not take the wake-only short-circuit: {json}"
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
        "orch.recv must carry outcome=courtesy: {span}"
    );
    assert_eq!(span["attrs"]["route_path"], Value::String("claimed".into()));
    assert!(
        span["attrs"].get("reprompt").is_none(),
        "no reprompt attr on a courtesy turn: {span}"
    );
    assert!(
        span["attrs"].get("stripped_empty").is_none(),
        "no stripped_empty attr on a courtesy turn: {span}"
    );

    if let Some(prev) = previous_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// "thank you, play Radio 4": courtesy matching is exact, so a courtesy
/// prefix on a real command is not a courtesy turn — it routes through the
/// normal skill pipeline (BBC live radio).
// spec: speech-understanding/a-courtesy-prefix-on-a-real-command-routes-normally
#[test]
fn courtesy_prefix_on_a_real_command_routes_normally() {
    let _guard = env_guard();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    // The routing LLM answers play_live_radio. A courtesy claim would end the
    // turn before it is ever asked; the normal pipeline reaches it.
    let (asr_url, ollama) = rt.block_on(async {
        let ollama = spawn_ollama_returning_tool(
            "play_live_radio",
            serde_json::json!({ "station": "radio4", "heard_text": "thank you, play Radio 4" }),
        )
        .await;
        (spawn_asr_stub("thank you, play Radio 4").await, ollama)
    });
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let mut cfg = test_config();
    cfg.asr_url = asr_url;

    let app = router(ServerState::new(cfg).expect("server state"));
    test_capture_start();
    let response = rt.block_on(async {
        app.oneshot(multipart_listen_request(
            "rb-courtesy-4",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some("0.95"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response")
    });

    let body = rt.block_on(async { to_bytes(response.into_body(), usize::MAX).await.unwrap() });
    let json: Value = serde_json::from_slice(&body).expect("listen body JSON");
    assert_eq!(
        json["tool"],
        Value::String("play_live_radio".to_string()),
        "a courtesy prefix must not swallow the command: {json}"
    );

    let span = recv_span(&test_capture_take());
    assert_ne!(
        span["attrs"]["outcome"],
        Value::String("courtesy".to_string()),
        "not a courtesy turn: {span}"
    );

    if let Some(prev) = previous_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// Inside an OPEN follow-up window, a bare courtesy phrase closes the
/// window silently — no "Okay." ack, no new turn.
// spec: continued-conversation/thank-you-inside-an-open-window-closes-it-without-an-ack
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

/// What a follow-up-window reply left behind: the `/listen` body, what Piper
/// was asked to say, whether the window is still open, the playback intent
/// after the turn, and whether the listen window that ducked playback ended.
struct WindowReply {
    json: Value,
    spoken: Vec<String>,
    window_open: bool,
    intent: radiobox_orchestrator::conversation::PlaybackIntent,
    listen_held: bool,
}

/// A follow-up window opens, then `transcript` arrives as the window's reply.
/// With `ducked`, playback is playing and a wake ducks it first, so the window
/// is held under that listen token; without it there is no listen token, so
/// only the reply handler itself can close the window (the end-of-listen
/// backstop has nothing to end). The LLM is unreachable, so anything that ran
/// a turn would fail loudly.
fn reply_in_window(transcript: &'static str, request_id: &str, ducked: bool) -> WindowReply {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (asr_url, piper, piper_calls) = rt.block_on(async {
        let asr_url = spawn_asr_stub(transcript).await;
        let (piper, calls) = spawn_piper_capturing_text().await;
        (asr_url, piper, calls)
    });

    let mut cfg = test_config();
    cfg.asr_url = asr_url;
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();

    let state = ServerState::new(cfg).expect("server state");
    let token = rt.block_on(async {
        let token = if ducked {
            state
                .conversation
                .note_provider_playing(radiobox_orchestrator::spotify::Provider::Bbc)
                .await;
            let token = state.conversation.start(&state).await;
            assert!(
                matches!(
                    state.conversation.intent().await,
                    radiobox_orchestrator::conversation::PlaybackIntent::ListenDucked { .. }
                ),
                "precondition: playback is ducked under the listen window"
            );
            Some(token)
        } else {
            None
        };
        state
            .conversation
            .open_follow_up(
                closed_clarification(),
                Instant::now() + Duration::from_secs(30),
                0,
            )
            .await;
        assert!(
            state.conversation.is_awaiting_follow_up().await,
            "precondition: the follow-up window is open"
        );
        token
    });

    let app = router(state.clone());
    let response = rt.block_on(async {
        app.oneshot(multipart_listen_request(
            request_id,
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

    let (window_open, intent, listen_held) = rt.block_on(async {
        (
            state.conversation.is_awaiting_follow_up().await,
            state.conversation.intent().await,
            token.is_some() && state.conversation.current().await == token,
        )
    });
    let spoken = piper_calls.lock().unwrap().clone();

    if let Some(prev) = previous_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
    WindowReply {
        json,
        spoken,
        window_open,
        intent,
        listen_held,
    }
}

/// "thank you" in an open window over ducked playback: the window closes,
/// no turn runs, Piper is never called, and the duck is lifted (the listen
/// window ends and playback intent returns to `Playing`). Here the listen
/// token's end also closes the window, so the reply handler's own close is
/// proven by `courtesy_inside_follow_up_window_closes_it_silently`, which has
/// no listen token.
// spec: continued-conversation/thank-you-inside-an-open-window-closes-it-without-an-ack
#[test]
fn thank_you_in_a_ducked_window_closes_it_silently_and_restores_playback() {
    let _guard = env_guard();
    let reply = reply_in_window("Thank you.", "rb-courtesy-5", true);

    assert_eq!(
        reply.json["result"],
        serde_json::json!({ "follow_up": "courtesy" }),
        "courtesy closes the window and runs nothing: {}",
        reply.json
    );
    assert!(reply.json.get("tool").map_or(true, Value::is_null), "no tool ran: {}", reply.json);
    assert!(!reply.window_open, "the follow-up window must be closed");
    assert!(
        reply.spoken.is_empty(),
        "a courtesy sign-off speaks nothing — Piper got {:?}",
        reply.spoken
    );
    assert!(!reply.listen_held, "the listen window holding the duck must end");
    assert_eq!(
        reply.intent,
        radiobox_orchestrator::conversation::PlaybackIntent::Playing,
        "ducked playback must be restored"
    );
}

/// "no thank you" in an open window is a DISMISSAL, not a courtesy
/// sign-off: the window closes with the brief "Okay." ack. No listen token
/// holds the window, so the reply handler alone must close it.
// spec: continued-conversation/a-negated-courtesy-reply-is-still-a-dismissal
#[test]
fn no_thank_you_in_a_window_is_a_dismissal_with_the_brief_ack() {
    let _guard = env_guard();
    let reply = reply_in_window("No thank you.", "rb-courtesy-6", false);

    assert_eq!(
        reply.json["result"],
        serde_json::json!({ "follow_up": "dismissed" }),
        "a negated courtesy reply is handled as a dismissal: {}",
        reply.json
    );
    assert!(!reply.window_open, "the follow-up window must be closed");
    assert_eq!(
        reply.spoken,
        vec!["Okay.".to_string()],
        "a dismissal gets the brief ack, unlike a courtesy sign-off"
    );
}

fn stages(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter_map(|v| v["stage"].as_str().map(str::to_string))
        .collect()
}

/// A bare courtesy phrase is a successful, terminal turn: its `orch.recv`
/// span is `ok=true` with `outcome=courtesy`, and nothing is spoken so no
/// `orch.tts.error` span is emitted.
// spec: latency-observability/a-courtesy-turn-stamps-outcome-courtesy-on-a-successful-recv-span
#[test]
fn courtesy_turn_recv_span_is_ok_with_outcome_courtesy_and_no_tts_error() {
    let _guard = env_guard();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (asr_url, piper) = rt.block_on(async {
        let asr_url = spawn_asr_stub("Thank you.").await;
        let (piper, _calls) = spawn_piper_capturing_text().await;
        (asr_url, piper)
    });

    let mut cfg = test_config();
    cfg.asr_url = asr_url;
    cfg.tts_enabled = true;
    cfg.tts_url = piper.base_url.clone();
    cfg.no_route_wake_confidence = 0.80;

    let app = router(ServerState::new(cfg).expect("server state"));
    test_capture_start();
    let response = rt.block_on(async {
        app.oneshot(multipart_listen_request(
            "rb-courtesy-7",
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
    let lines = test_capture_take();

    let span = recv_span(&lines);
    assert_eq!(span["ok"], Value::Bool(true), "courtesy recv span must be ok: {span}");
    assert_eq!(
        span["attrs"]["outcome"],
        Value::String("courtesy".to_string()),
        "orch.recv must carry outcome=courtesy: {span}"
    );
    let stages = stages(&lines);
    assert!(
        !stages.iter().any(|s| s == "orch.tts.error"),
        "a courtesy turn must emit no orch.tts.error span; got {stages:?}"
    );

    if let Some(prev) = previous_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// An ordinary turn routed to a skill (maths `calculate`) that completes
/// successfully: `orch.recv` is `ok=true` and carries no `outcome` attr.
// spec: latency-observability/an-ordinary-successful-turn-carries-no-outcome
#[test]
fn ordinary_successful_skill_turn_recv_span_carries_no_outcome() {
    let _guard = env_guard();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    let (asr_url, ollama) = rt.block_on(async {
        let ollama = spawn_ollama_returning_tool(
            "calculate",
            serde_json::json!({
                "expression": "(20/100)*80",
                "heard_text": "what is twenty percent of eighty"
            }),
        )
        .await;
        (spawn_asr_stub("What is twenty percent of eighty?").await, ollama)
    });
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let mut cfg = test_config();
    cfg.asr_url = asr_url;

    let app = router(ServerState::new(cfg).expect("server state"));
    test_capture_start();
    let response = rt.block_on(async {
        app.oneshot(multipart_listen_request(
            "rb-courtesy-8",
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
    assert_eq!(json["ok"], Value::Bool(true), "the skill turn must succeed: {json}");
    assert_eq!(
        json["tool"],
        Value::String("calculate".to_string()),
        "the turn must be routed to the maths skill: {json}"
    );

    let span = recv_span(&test_capture_take());
    assert_eq!(span["ok"], Value::Bool(true), "recv span must be ok: {span}");
    assert!(
        span["attrs"].get("outcome").is_none(),
        "an ordinary successful turn carries no outcome attr: {span}"
    );

    if let Some(prev) = previous_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}
