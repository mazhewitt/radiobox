//! `/listen` end-to-end tests covering ASR-failure fallback shape,
//! source-field defaulting, wakeword metadata pass-through, no-toolcall
//! recovery, and the chime-override path on /listen (mirrors the /say
//! test in http_say_playback).

mod http_common;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_common::span::{test_capture_start, test_capture_take};
use radiobox_orchestrator::config::AsrFallback;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;

#[tokio::test]
async fn listen_returns_503_when_ollama_is_unreachable_and_health_stays_200() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let app = router(ServerState::new(test_config()).expect("server state"));

    let listen_response = app
        .clone()
        .oneshot(multipart_listen_request(
            "radiobox-boundary-1",
            "RIFFfakeWAVE",
            None,
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");

    assert_eq!(listen_response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let listen_body = to_bytes(listen_response.into_body(), usize::MAX)
        .await
        .expect("listen body bytes");
    let listen_json: Value = serde_json::from_slice(&listen_body).expect("listen JSON");
    assert_eq!(listen_json["ok"], Value::Bool(false));
    assert_eq!(
        listen_json["error"]["kind"],
        Value::String("ollama_unreachable".to_string())
    );

    let health_response = app
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .expect("health request"),
        )
        .await
        .expect("health response");

    assert_eq!(health_response.status(), StatusCode::OK);
    let health_body = to_bytes(health_response.into_body(), usize::MAX)
        .await
        .expect("health body bytes");
    let health_json: Value = serde_json::from_slice(&health_body).expect("health JSON");
    assert_eq!(health_json["orchestrator"]["running"], Value::Bool(true));
    assert_eq!(health_json["ollama"]["reachable"], Value::Bool(false));

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

#[tokio::test]
async fn listen_defaults_to_cli_source_when_source_field_is_absent() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let app = router(ServerState::new(test_config()).expect("server state"));

    let response_without_source = app
        .clone()
        .oneshot(multipart_listen_request(
            "radiobox-boundary-2",
            "RIFFfakeWAVE",
            None,
            None,
            None,
            None,
        ))
        .await
        .expect("listen response without source");
    let status_without_source = response_without_source.status();
    let body_without_source = to_bytes(response_without_source.into_body(), usize::MAX)
        .await
        .expect("body without source");

    let response_with_cli_source = app
        .oneshot(multipart_listen_request(
            "radiobox-boundary-3",
            "RIFFfakeWAVE",
            Some("cli"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response with source");
    let status_with_cli_source = response_with_cli_source.status();
    let body_with_cli_source = to_bytes(response_with_cli_source.into_body(), usize::MAX)
        .await
        .expect("body with source");

    assert_eq!(status_without_source, status_with_cli_source);
    assert_eq!(body_without_source, body_with_cli_source);

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

#[tokio::test]
async fn listen_wakeword_metadata_keeps_response_envelope_unchanged_for_equivalent_wav() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let app = router(ServerState::new(test_config()).expect("server state"));

    let response_cli = app
        .clone()
        .oneshot(multipart_listen_request(
            "radiobox-boundary-4",
            "RIFFfakeWAVE",
            Some("cli"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen cli response");
    let status_cli = response_cli.status();
    let body_cli = to_bytes(response_cli.into_body(), usize::MAX)
        .await
        .expect("listen cli body");

    let response_wakeword = app
        .oneshot(multipart_listen_request(
            "radiobox-boundary-5",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some("0.88"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen wakeword response");
    let status_wakeword = response_wakeword.status();
    let body_wakeword = to_bytes(response_wakeword.into_body(), usize::MAX)
        .await
        .expect("listen wakeword body");

    assert_eq!(status_cli, status_wakeword);
    assert_eq!(body_cli, body_wakeword);

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

#[tokio::test]
async fn listen_no_toolcall_resumes_when_prior_listen_window_ducked() {
    // A no-route turn (the model replied with prose — empty/unintelligible
    // transcript) is a graceful USER non-event, not an orchestrator fault:
    // it returns 200 OK with a `no_speech` refused outcome (no error body),
    // and still resumes playback only when PlaybackIntent was `ListenDucked`
    // (i.e. a `/listening/start` ducked something prior). Simulate that here
    // by transitioning the state machine manually and arming a listen-window
    // token — same effect as a real /listening/start.
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let ollama = spawn_prose_ollama_stub().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let (resolver, requests) = spawn_unpause_tracking_resolver().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();

    let state = ServerState::new(cfg).expect("server state");
    // Simulate a preceding /listening/start that ducked playback:
    // mark provider as playing, then open a listen window (which
    // transitions Playing → ListenDucked under one lock).
    state
        .conversation
        .note_provider_playing(radiobox_orchestrator::spotify::Provider::Bbc)
        .await;
    let _token = state.conversation.start(&state).await;

    let app = router(state.clone());

    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-boundary-6",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some("0.88"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen wakeword response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("listen wakeword body");
    let json: Value = serde_json::from_slice(&body).expect("listen wakeword JSON");

    // Graceful non-event: ok:false, no error body, `no_speech` result.
    assert_eq!(json["ok"], Value::Bool(false));
    assert_eq!(json["tool"], Value::Null);
    assert_eq!(
        json["result"]["state"],
        Value::String("no_speech".to_string())
    );
    assert_eq!(json["error"], Value::Null);

    // Ducked BBC still resumes at end-of-listen.
    let requests = requests.lock().expect("tracked requests lock");
    assert_eq!(requests.as_slice(), ["unpause"]);

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// Regression for `.scratch/bbc-doesnt-resume-after-volume-change`: a
/// SUCCESSFUL volume command spoken during a ducked BBC listen window must
/// resume BBC at end-of-listen (fire `/unpause`), not leave it paused. The
/// volume skill never touches `PlaybackIntent`, so the window stays
/// `ListenDucked` and `complete` → `attempt_implicit_unpause` must run.
#[tokio::test]
async fn listen_volume_command_resumes_ducked_bbc() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    // Audio → ASR(unreachable) → GemmaText fallback hits this /api/chat stub,
    // which returns a playback_control volume_up tool call (same shape the
    // real model emits for "louder").
    let ollama = spawn_ollama_returning_tool(
        "playback_control",
        json!({ "action": "volume_up", "heard_text": "louder" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let (resolver, requests) = spawn_volume_unpause_tracking_resolver().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();

    let state = ServerState::new(cfg).expect("server state");
    // Simulate a preceding /listening/start that ducked BBC playback
    // (Playing → ListenDucked under one lock).
    state
        .conversation
        .note_provider_playing(radiobox_orchestrator::spotify::Provider::Bbc)
        .await;
    let _token = state.conversation.start(&state).await;

    let app = router(state.clone());

    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-boundary-volume",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some("0.88"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen wakeword response");

    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("listen wakeword body");
    let json: Value = serde_json::from_slice(&body).expect("listen wakeword JSON");
    assert_eq!(
        status,
        StatusCode::OK,
        "volume command should succeed: {json}"
    );
    assert_eq!(json["ok"], Value::Bool(true));
    assert_eq!(json["tool"], Value::String("playback_control".to_string()));

    let requests = requests.lock().expect("tracked requests lock");
    // The volume reached the host mixer, AND BBC resumed at end-of-listen.
    assert_eq!(
        requests.as_slice(),
        ["volume/host", "unpause"],
        "expected volume applied then BBC resumed, got {requests:?}"
    );

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// `audible-no-route-feedback` + `.scratch/voice-help/04-no-route-teaching-backstop.md`:
/// a confident wakeword turn that the LLM declines (no tool call) speaks the
/// capability-teaching backstop — not the old "Sorry, I didn't get that."
/// (which sounded like a mishearing) and not the generic
/// "Sorry, something went wrong." — exactly once via the Piper path.
#[tokio::test]
async fn listen_confident_no_route_speaks_the_teaching_line() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let ollama = spawn_prose_ollama_stub().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let (piper_url, piper_calls) = spawn_piper_stub().await;
    let mut cfg = test_config();
    cfg.tts_enabled = true;
    cfg.tts_url = piper_url;
    // 0.92 ≥ default 0.80 → confident → speaks.
    cfg.no_route_wake_confidence = 0.80;

    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-noroute-hi",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some("0.92"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response");

    // No-route is a graceful non-event, not an error (200, not 500).
    assert_eq!(response.status(), StatusCode::OK);

    let calls = piper_calls.lock().unwrap().clone();
    assert_eq!(
        calls.len(),
        1,
        "Piper should be called exactly once with the apology, got {calls:?}"
    );
    assert_eq!(
        calls[0],
        radiobox_common::help_topics::no_route_teaching(),
        "Piper phrase was not the no-route teaching backstop"
    );

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// `audible-no-route-feedback`: a low-confidence wakeword no-route turn stays
/// silent (preserves false-wake quietness) — Piper is never called.
#[tokio::test]
async fn listen_low_confidence_no_route_stays_silent() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let ollama = spawn_prose_ollama_stub().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let (piper_url, piper_calls) = spawn_piper_stub().await;
    let mut cfg = test_config();
    cfg.tts_enabled = true;
    cfg.tts_url = piper_url;
    cfg.no_route_wake_confidence = 0.80;

    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-noroute-lo",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            // 0.55 < 0.80 → accidental wake → silent.
            Some("0.55"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response");

    // No-route is a graceful non-event, not an error (200, not 500).
    assert_eq!(response.status(), StatusCode::OK);

    let calls = piper_calls.lock().unwrap().clone();
    assert!(
        calls.is_empty(),
        "Piper should not be called on a low-confidence no-route turn, got {calls:?}"
    );

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

#[tokio::test]
async fn listen_start_timer_via_audio_round_trip() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "start_timer",
        json!({ "duration_secs": 600, "heard_text": "set a 10 minute timer" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let (sat, sat_calls) = spawn_canned_satellite().await;
    let (piper, piper_count) = spawn_piper_ok().await;
    let state = ServerState::new(config_with_tts_satellite(&piper.base_url, &sat.base_url))
        .expect("server state");
    let app = router(state.clone());
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-bdy-st",
            "RIFFfakeWAVE",
            None,
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["tool"], Value::String("start_timer".into()));
    // Audible contract: the timer-set WAV is dispatched to the satellite,
    // not merely named in a (now-removed) `canned_ack` envelope field.
    assert!(json["result"].get("canned_ack").is_none());
    assert_eq!(
        sat_calls.lock().unwrap().play_canned,
        vec!["timer-set-10-minutes".to_string()],
    );
    assert_eq!(*piper_count.lock().unwrap(), 0, "canned path skips Piper");
    assert!(!state.timer_service.snapshot().is_empty());
}

#[tokio::test]
async fn listen_playback_stop_during_chime_overrides_to_silence() {
    let _guard = env_guard();
    let ollama = spawn_ollama_returning_tool(
        "playback_control",
        json!({ "action": "stop", "heard_text": "stop" }),
    )
    .await;
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let satellite = spawn_hanging_satellite_stub().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.satellite_url = satellite.base_url.clone();
    let state = ServerState::new(cfg).expect("server state");

    state.chime.fire();
    let started = std::time::Instant::now();
    while !state.chime.is_active() {
        if started.elapsed() > std::time::Duration::from_millis(200) {
            panic!("chime never went active");
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }

    let app = router(state.clone());
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-bdy-cs",
            "RIFFfakeWAVE",
            None,
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["tool"], Value::String("silence_chime".into()));
}

/// `.scratch/voice-help/04-no-route-teaching-backstop.md` (gate: "keep the
/// no-route reason distinguishable in logs"): the `orch.recv` span carries
/// `no_route_response=teaching` when the backstop is spoken, so wake-confidence
/// analytics can still separate spoken from suppressed no-route turns after the
/// wording change.
#[tokio::test(flavor = "multi_thread")]
async fn listen_confident_no_route_span_marks_the_teaching_response() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let ollama = spawn_prose_ollama_stub().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let (piper_url, _piper_calls) = spawn_piper_stub().await;
    let mut cfg = test_config();
    cfg.tts_enabled = true;
    cfg.tts_url = piper_url;
    cfg.no_route_wake_confidence = 0.80;

    let app = router(ServerState::new(cfg).expect("server state"));
    test_capture_start();
    let app2 = app.clone();
    tokio::task::block_in_place(|| {
        tokio::runtime::Handle::current().block_on(async move {
            app2.oneshot(multipart_listen_request(
                "radiobox-noroute-span-hi",
                "RIFFfakeWAVE",
                Some("wakeword"),
                Some("4000"),
                Some("0.92"),
                Some("hey_jarvis"),
            ))
            .await
            .expect("listen response");
        });
    });
    let lines = test_capture_take();

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }

    let recv = recv_span(&lines);
    assert_eq!(
        recv["attrs"]["outcome"],
        json!("no_speech"),
        "recv span outcome must stay no_speech; span: {recv}"
    );
    assert_eq!(
        recv["attrs"]["no_route_response"],
        json!("teaching"),
        "confident no-route must be logged as the teaching response; span: {recv}"
    );
}

/// Counterpart to the above: a low-confidence wake stays silent AND is logged
/// as `no_route_response=silent`, so the false-wake analytics split survives.
#[tokio::test(flavor = "multi_thread")]
async fn listen_low_confidence_no_route_span_marks_silent() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let ollama = spawn_prose_ollama_stub().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let (piper_url, piper_calls) = spawn_piper_stub().await;
    let mut cfg = test_config();
    cfg.tts_enabled = true;
    cfg.tts_url = piper_url;
    cfg.no_route_wake_confidence = 0.80;

    let app = router(ServerState::new(cfg).expect("server state"));
    test_capture_start();
    let app2 = app.clone();
    tokio::task::block_in_place(|| {
        tokio::runtime::Handle::current().block_on(async move {
            app2.oneshot(multipart_listen_request(
                "radiobox-noroute-span-lo",
                "RIFFfakeWAVE",
                Some("wakeword"),
                Some("4000"),
                Some("0.55"),
                Some("hey_jarvis"),
            ))
            .await
            .expect("listen response");
        });
    });
    let lines = test_capture_take();

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }

    assert!(
        piper_calls.lock().unwrap().is_empty(),
        "a low-confidence no-route wake must stay silent (no capabilities pitch to an empty room)"
    );
    let recv = recv_span(&lines);
    assert_eq!(
        recv["attrs"]["no_route_response"],
        json!("silent"),
        "suppressed no-route must be logged as silent; span: {recv}"
    );
}

/// Spec (`speech-understanding`, "Non-wakeword source always speaks"): a CLI
/// turn has no wake confidence to gate on, so the teaching backstop is spoken.
// spec: speech-understanding/non-wakeword-source-always-speaks
#[tokio::test]
async fn listen_non_wakeword_source_no_route_speaks_the_teaching_line() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let ollama = spawn_prose_ollama_stub().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let (piper_url, piper_calls) = spawn_piper_stub().await;
    let mut cfg = test_config();
    cfg.tts_enabled = true;
    cfg.tts_url = piper_url;
    cfg.no_route_wake_confidence = 0.80;

    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-noroute-cli",
            "RIFFfakeWAVE",
            Some("cli"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");

    assert_eq!(response.status(), StatusCode::OK);

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }

    let calls = piper_calls.lock().unwrap().clone();
    assert_eq!(
        calls,
        vec![radiobox_common::help_topics::no_route_teaching()],
        "a CLI no-route turn must speak the teaching backstop exactly once"
    );
}

/// The single `orch.recv` span from a captured span-line batch.
fn recv_span(lines: &[String]) -> Value {
    let spans: Vec<Value> = lines
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["stage"] == "orch.recv")
        .collect();
    assert_eq!(
        spans.len(),
        1,
        "expected exactly one orch.recv span, got {}: lines={lines:?}",
        spans.len()
    );
    spans[0].clone()
}

async fn spawn_piper_stub() -> (String, Arc<Mutex<Vec<String>>>) {
    let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let tracked = captured.clone();
    let router = Router::new().route(
        "/speak",
        post(move |Json(body): Json<Value>| {
            let tracked = tracked.clone();
            async move {
                if let Some(text) = body.get("text").and_then(|v| v.as_str()) {
                    tracked.lock().unwrap().push(text.to_string());
                }
                Json(json!({
                    "success": true,
                    "duration_ms": 1234,
                    "audio_out": "default",
                    "voice": "en_GB-test",
                    "chars": 64,
                }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (format!("http://{}", addr), captured)
}

/// Spec: "ASR unreachable surfaces as error TTS" — when `RADIOBOX_ASR_FALLBACK=error`
/// and the ASR server is unreachable, `/listen` SHALL (1) speak a Piper error TTS,
/// (2) return 5xx to the satellite, (3) never invoke the LLM.
#[tokio::test]
async fn listen_asr_unreachable_with_error_fallback_speaks_piper_and_returns_5xx() {
    let _guard = env_guard();
    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (piper_url, piper_calls) = spawn_piper_stub().await;
    let mut cfg = test_config();
    cfg.asr_fallback = AsrFallback::Error;
    cfg.tts_enabled = true;
    cfg.tts_url = piper_url;

    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-asr-err",
            "RIFFfakeWAVE",
            None,
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");

    assert!(
        response.status().is_server_error(),
        "expected 5xx, got {}",
        response.status()
    );

    let calls = piper_calls.lock().unwrap().clone();
    assert_eq!(
        calls.len(),
        1,
        "Piper should be called exactly once, got {calls:?}"
    );
    assert!(
        calls[0].to_lowercase().contains("couldn't hear")
            || calls[0].to_lowercase().contains("could not hear"),
        "Piper phrase did not match the expected error TTS: {:?}",
        calls[0]
    );

    if let Some(v) = prev_ollama {
        std::env::set_var("OLLAMA_BASE_URL", v);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// Prod incident 2026-07-08 (turn 2aae3544): the aggregator LLM call ran
/// 29.5 s — past the satellite's 30 s read timeout — so the turn was
/// silently swallowed (the orchestrator's eventual error went to a closed
/// socket). The orchestrator must put its OWN deadline on intent LLM
/// calls, well inside the satellite's 30 s, so a runaway generation fails
/// while the spoken error is still audible. See
/// `.scratch/voice-turn-mixup/03-aggregator-runs-to-satellite-timeout.md`.
#[tokio::test]
async fn listen_aggregator_call_is_bounded_by_intent_deadline() {
    let _guard = env_guard();

    // Ollama stub that stalls 8 s before answering — a slow runaway
    // generation, NOT an unreachable server (TCP connects fine).
    let stall = Router::new().route(
        "/api/chat",
        post(|| async {
            tokio::time::sleep(std::time::Duration::from_secs(8)).await;
            Json(json!({
                "message": { "role": "assistant", "content": "too late" },
                "done": true,
                "done_reason": "stop"
            }))
        }),
    );
    let ollama = spawn_server(stall).await;
    let prev_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());
    let prev_deadline = std::env::var("RADIOBOX_INTENT_LLM_DEADLINE_SECS").ok();
    std::env::set_var("RADIOBOX_INTENT_LLM_DEADLINE_SECS", "1");

    let app = router(ServerState::new(test_config()).expect("server state"));

    // Default test config: ASR is unreachable with GemmaText fallback, so
    // the turn routes to the LLM aggregator — which hits the stalling stub.
    let started = std::time::Instant::now();
    let response = app
        .oneshot(multipart_listen_request(
            "rb-deadline-1",
            "RIFFfakeWAVE",
            None,
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    let elapsed = started.elapsed();

    assert!(
        elapsed < std::time::Duration::from_secs(5),
        "aggregator call must be cut off by the 1 s intent deadline, \
         but /listen took {elapsed:?}"
    );
    assert!(
        response.status().is_server_error(),
        "a deadline fire must surface as a server error (got {})",
        response.status()
    );

    if let Some(v) = prev_deadline {
        std::env::set_var("RADIOBOX_INTENT_LLM_DEADLINE_SECS", v);
    } else {
        std::env::remove_var("RADIOBOX_INTENT_LLM_DEADLINE_SECS");
    }
    if let Some(v) = prev_ollama {
        std::env::set_var("OLLAMA_BASE_URL", v);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// Stub gRPC ASR service — mirrors the pattern in
/// `tests/http_listen_follow_up.rs` (itself mirroring
/// `radiobox-asr-client/tests/channel_reuse.rs`).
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

/// Blocker 2 (critic review, issue 03 fuzzy-wake-prefix-strip): exercises
/// the actual `/listen` handler wiring for `source=wakeword`, not just the
/// pure `wake_phrase` unit tests. A real ASR stub returns a small.en-style
/// fuzzy wake-prefix mis-rendering ("my job is <command>." — see
/// `.scratch/archive/voice-reliability/03-fuzzy-wake-prefix-strip.md`), and
/// the test proves the downstream route saw the fuzzy-stripped remainder
/// ("louder."), not the raw transcript, WITHOUT needing to capture an
/// outgoing LLM prompt: "louder." normalizes to "louder", which the
/// closed-vocab `playback_control` volume regex claims directly — no LLM call
/// at all — and succeeds deterministically with `volume_up`. If the fuzzy
/// strip did NOT run, the raw "my job is louder." would match no anchored
/// regex, fall through every regex-claiming skill, and reach the LLM
/// aggregator instead — which fails with the deterministic
/// `ollama_unreachable` (OLLAMA_BASE_URL is pinned to an unreachable address
/// below, same pattern as
/// `listen_returns_503_when_ollama_is_unreachable_and_health_stays_200`).
///
/// The command is "louder", not the original F2 sighting "resume": since
/// .scratch/bbc-resume-after-pause/05 the short-resume shortcut claims raw
/// "my job is resume." as bare Resume too, so a resume transcript can no
/// longer tell the stripped path from the unstripped one.
#[tokio::test]
async fn listen_wakeword_fuzzy_strip_reaches_playback_regex_not_raw_transcript() {
    let _guard = env_guard();
    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let asr_url = spawn_asr_stub("my job is louder.").await;
    let mut config = test_config();
    config.asr_url = asr_url;

    let app = router(ServerState::new(config).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "rb-fuzzy-strip-wiring-1",
            "RIFFfakeWAVE",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");

    let body_bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("listen body bytes");
    let body: Value = serde_json::from_slice(&body_bytes).expect("listen JSON");

    assert_eq!(
        body["ok"],
        Value::Bool(true),
        "expected the fuzzy-stripped \"louder.\" to reach the playback_control \
         volume regex claim — got {body}. An ollama_unreachable error here would mean \
         the raw, unstripped transcript reached the LLM aggregator instead."
    );
    assert_eq!(body["tool"], Value::String("playback_control".to_string()));
    assert_eq!(
        body["result"]["action"],
        Value::String("volume_up".to_string())
    );

    if let Some(prev) = previous_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// Spec (`speech-understanding`, "/listen always invokes ASR on a wake-captured
/// WAV"): a `source=wakeword` WAV reaches the ASR `Transcribe` RPC BEFORE any
/// LLM call, and the only utterance text the LLM sees is the transcript with
/// the wake phrase stripped — asserted as exact equality on every `/api/chat`
/// body, with no audio (`images`) riding alongside. One ordered event log is
/// shared by the ASR stub and the Ollama stub so "before" is observed, not
/// assumed; the transcript
/// ("tell me about otters") matches no closed-vocab regex, so it falls through
/// to the LLM aggregator.
// spec: speech-understanding/listen-always-invokes-asr-on-a-wake-captured-wav
#[tokio::test]
async fn listen_wakeword_wav_hits_asr_before_llm_and_llm_sees_only_stripped_text() {
    struct OrderedAsr {
        log: Arc<Mutex<Vec<String>>>,
    }
    #[tonic::async_trait]
    impl Asr for OrderedAsr {
        async fn transcribe(
            &self,
            _req: TonicRequest<TranscribeRequest>,
        ) -> Result<TonicResponse<TranscribeResponse>, Status> {
            self.log.lock().unwrap().push("asr".to_string());
            Ok(TonicResponse::new(TranscribeResponse {
                transcript: "Hey Jarvis, tell me about otters.".to_string(),
                dur_ms: 1,
                model_id: "stub".to_string(),
            }))
        }
    }

    let _guard = env_guard();
    let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let llm_bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind asr stub");
    let asr_addr = listener.local_addr().expect("asr addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    let asr_log = log.clone();
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(OrderedAsr { log: asr_log }))
            .serve_with_incoming(incoming)
            .await
            .expect("asr stub serve");
    });

    let (llm_log, llm_seen) = (log.clone(), llm_bodies.clone());
    let ollama = spawn_server(Router::new().route(
        "/api/chat",
        post(move |Json(body): Json<Value>| {
            let (log, seen) = (llm_log.clone(), llm_seen.clone());
            async move {
                log.lock().unwrap().push("llm".to_string());
                seen.lock().unwrap().push(body);
                Json(json!({
                    "message": { "role": "assistant", "content": "" },
                    "done": true,
                    "done_reason": "stop"
                }))
            }
        }),
    ))
    .await;
    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

    let mut cfg = test_config();
    cfg.asr_url = format!("http://{asr_addr}");
    let app = router(ServerState::new(cfg).expect("server state"));
    let _ = app
        .oneshot(multipart_listen_request(
            "rb-asr-first-1",
            "RIFFfakeWAVE",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");

    let events = log.lock().unwrap().clone();
    assert_eq!(
        events.first().map(String::as_str),
        Some("asr"),
        "events: {events:?}"
    );
    assert!(
        events.iter().any(|e| e == "llm"),
        "turn must reach the LLM: {events:?}"
    );

    // "Only utterance text": every /api/chat call carries exactly one user
    // message whose content is the stripped transcript, verbatim (a JSON
    // string, not a multimodal array), and no audio rides alongside it —
    // Gemma audio would go in an `images` field, top-level or per-message.
    let bodies = llm_bodies.lock().unwrap().clone();
    assert!(!bodies.is_empty(), "LLM was never called");
    for body in &bodies {
        assert!(
            body.get("images").is_none(),
            "audio sent to the LLM: {body}"
        );
        let messages = body["messages"].as_array().expect("messages array");
        assert!(
            messages.iter().all(|m| m.get("images").is_none()),
            "audio sent to the LLM in a message: {body}"
        );
        let user: Vec<&Value> = messages
            .iter()
            .filter(|m| m["role"] != "system")
            .map(|m| &m["content"])
            .collect();
        assert_eq!(
            user,
            vec![&Value::String("tell me about otters.".to_string())],
            "the stripped transcript must be the only utterance text: {body}"
        );
    }

    if let Some(prev) = previous_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// Spec (`speech-understanding`, "CLI stop audio resolves to playback
/// control"): `stop.wav` posted with source `cli` while resolver playback is
/// `playing` reports tool `playback_control`, action `stop` and `heard_text`.
/// The resolver stub is stateful: `/stop` is only accepted (and `/state`
/// flips to stopped) if the stub was `playing`, so the stop really lands.
// spec: speech-understanding/cli-stop-audio-resolves-to-playback-control
#[tokio::test]
async fn listen_cli_stop_audio_resolves_to_playback_control_stop() {
    use axum::routing::get;
    use radiobox_orchestrator::resolve::contracts::contract;

    let _guard = env_guard();
    let previous_ollama = std::env::var("OLLAMA_BASE_URL").ok();
    // Unreachable LLM: only the deterministic stop claim can succeed.
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let playing = Arc::new(Mutex::new(true));
    let stop_calls = Arc::new(Mutex::new(0u32));
    let (p1, p2, c2) = (playing.clone(), playing.clone(), stop_calls.clone());
    let router_stub = Router::new()
        .route(
            "/state",
            get(move || {
                let playing = p1.clone();
                async move {
                    if *playing.lock().unwrap() {
                        Json(contract("state/playing-live"))
                    } else {
                        Json(contract("state/stopped"))
                    }
                }
            }),
        )
        .route(
            "/stop",
            post(move || {
                let (playing, calls) = (p2.clone(), c2.clone());
                async move {
                    assert!(*playing.lock().unwrap(), "stop while not playing");
                    *playing.lock().unwrap() = false;
                    *calls.lock().unwrap() += 1;
                    Json(contract("state/stopped"))
                }
            }),
        );
    let resolver = spawn_server(router_stub).await;

    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    cfg.asr_url = spawn_asr_stub("stop").await;

    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-cli-stop-1",
            "RIFFfakeWAVE",
            Some("cli"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["tool"], Value::String("playback_control".into()), "{json}");
    assert_eq!(json["result"]["action"], Value::String("stop".into()));
    assert_eq!(json["result"]["heard_text"], Value::String("stop".into()));
    assert_eq!(*stop_calls.lock().unwrap(), 1, "resolver /stop hit once");

    if let Some(prev) = previous_ollama {
        std::env::set_var("OLLAMA_BASE_URL", prev);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// Stateful resolver stub for the voice zone switch: `GET /output/zone`
/// reports whichever zone the last `POST /output/zone` chose (kitchen to start
/// with), and every call is logged in order. `/pause` and `/unpause` answer
/// with the generated contract bodies. The same server stands in for Piper
/// (`/speak`) so the spoken reply lands in the same ordered log.
async fn spawn_zone_switch_resolver() -> (TestServer, Arc<Mutex<Vec<String>>>) {
    use axum::routing::get;
    use radiobox_orchestrator::resolve::contracts::contract;

    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let zone = Arc::new(Mutex::new("kitchen".to_string()));
    let (l1, l2, l3, l4, l5) = (
        log.clone(),
        log.clone(),
        log.clone(),
        log.clone(),
        log.clone(),
    );
    let (z1, z2) = (zone.clone(), zone.clone());

    let router = Router::new()
        .route(
            "/output/zone",
            get(move || {
                let (log, zone) = (l1.clone(), z1.clone());
                async move {
                    let z = zone.lock().unwrap().clone();
                    log.lock().unwrap().push(format!("get_zone({z})"));
                    Json(json!({ "zone": z, "preference": z, "active": true }))
                }
            })
            .post(move |Json(body): Json<Value>| {
                let (log, zone) = (l2.clone(), z2.clone());
                async move {
                    let z = body["zone"].as_str().unwrap_or_default().to_string();
                    *zone.lock().unwrap() = z.clone();
                    log.lock().unwrap().push(format!("set_zone({z})"));
                    Json(json!({ "ok": true, "zone": z }))
                }
            }),
        )
        .route(
            "/pause",
            post(move || {
                let log = l3.clone();
                async move {
                    log.lock().unwrap().push("pause".to_string());
                    Json(contract("state/paused"))
                }
            }),
        )
        .route(
            "/unpause",
            post(move || {
                let log = l4.clone();
                async move {
                    log.lock().unwrap().push("unpause".to_string());
                    Json(contract("unpause/playing"))
                }
            }),
        )
        .route(
            "/speak",
            post(move |Json(body): Json<Value>| {
                let log = l5.clone();
                async move {
                    let text = body["text"].as_str().unwrap_or_default().to_string();
                    log.lock().unwrap().push(format!("speak({text})"));
                    Json(json!({
                        "success": true,
                        "duration_ms": 1234,
                        "audio_out": "default",
                        "voice": "en_GB-test",
                        "chars": 64,
                    }))
                }
            }),
        );

    (spawn_server(router).await, log)
}

/// Wake (`/listening/start`) pauses kitchen BBC Radio 4; the user says "set
/// the speaker to the living room" (`/listen`); the zone switch reaches the
/// resolver while the content is still paused, the reply confirms the living
/// room, and only then does the end-of-listen resume fire `/unpause` — with
/// the resolver's zone already `living_room`. The resolver half (a paused
/// session respawned paused on the living_room sink, resumed in place by
/// `/unpause`) is proven by the row G live-radio test in
/// resolver/tests/unit/playback-behaviour/rowG-zone-reroute-keeps-pause.test.ts.
// spec: speaker-zones/a-voice-zone-switch-resumes-after-the-reply
#[tokio::test]
async fn listen_voice_zone_switch_resumes_on_the_living_room_after_the_reply() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    // The zone skill is a deterministic regex claim; no LLM is needed.
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (resolver, log) = spawn_zone_switch_resolver().await;
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver.base_url.clone();
    cfg.asr_url = spawn_asr_stub("set the speaker to the living room").await;
    cfg.tts_enabled = true;
    cfg.tts_url = resolver.base_url.clone();

    let state = ServerState::new(cfg).expect("server state");
    // BBC Radio 4 is playing (on the kitchen zone, per the stub).
    state
        .conversation
        .note_provider_playing(radiobox_orchestrator::spotify::Provider::Bbc)
        .await;
    let app = router(state.clone());

    // The user wakes the box.
    let start = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/listening/start")
                .body(Body::empty())
                .expect("listening/start request"),
        )
        .await
        .expect("listening/start response");
    assert_eq!(start.status(), StatusCode::OK);
    assert_eq!(
        log.lock().unwrap().as_slice(),
        ["get_zone(kitchen)", "pause"],
        "the wake pauses the kitchen content"
    );

    // ... and says "set the speaker to the living room".
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-boundary-zone-switch",
            "RIFFfakeWAVE",
            Some("wakeword"),
            Some("4000"),
            Some("0.88"),
            Some("hey_jarvis"),
        ))
        .await
        .expect("listen response");
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("listen body");
    let json: Value = serde_json::from_slice(&body).expect("listen JSON");
    assert_eq!(status, StatusCode::OK, "zone switch should succeed: {json}");
    assert_eq!(json["ok"], Value::Bool(true), "{json}");
    assert_eq!(json["result"]["zone"], "living_room", "{json}");

    // The move happened while still paused (no unpause before it), the reply
    // was spoken, and only then did the end-of-listen resume fire — onto the
    // living_room zone the resolver now reports.
    assert_eq!(
        log.lock().unwrap().as_slice(),
        [
            "get_zone(kitchen)",
            "pause",
            "set_zone(living_room)",
            "speak(OK, playing in the living room.)",
            "unpause"
        ],
        "expected pause, the zone move while paused, the spoken reply, then the end-of-listen resume"
    );
    assert_eq!(
        state.conversation.intent().await,
        radiobox_orchestrator::conversation::PlaybackIntent::Playing,
        "end-of-listen resume leaves the content playing"
    );

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }
}

/// One `/listen` turn from `source` whose ASR transcript is `transcript`,
/// with a Piper stub capturing every spoken line. Caller holds `env_guard()`.
/// Returns the status, the raw response body and the spoken lines.
async fn transcript_turn_speaking(
    transcript: &'static str,
    source: &str,
) -> (StatusCode, Vec<u8>, Vec<String>) {
    let (piper_url, piper_calls) = spawn_piper_stub().await;
    let mut cfg = test_config();
    cfg.asr_url = spawn_asr_stub(transcript).await;
    cfg.tts_enabled = true;
    cfg.tts_url = piper_url;
    let (confidence, model) = if source == "wakeword" {
        (Some("0.92"), Some("hey_jarvis"))
    } else {
        (None, None)
    };
    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-radio4-wav",
            "RIFFfakeWAVE",
            Some(source),
            confidence.map(|_| "4000"),
            confidence,
            model,
        ))
        .await
        .expect("listen response");
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("listen body")
        .to_vec();
    let spoken = piper_calls.lock().unwrap().clone();
    (status, body, spoken)
}

/// A wakeword-captured WAV that ASR transcribes as "play Radio 4" resolves
/// to `play_live_radio` on `bbc_radio_fourfm`, and its response envelope is
/// byte-identical to the same WAV uploaded with `source=cli`.
// spec: speech-understanding/wake-word-captured-utterance-requesting-a-live-station
#[tokio::test]
async fn listen_wakeword_wav_play_radio_4_resolves_station_with_cli_envelope() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    // Unreachable LLM: only the deterministic station claim can succeed.
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (wake_status, wake_body, _) = transcript_turn_speaking("play Radio 4", "wakeword").await;
    let (cli_status, cli_body, _) = transcript_turn_speaking("play Radio 4", "cli").await;

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }

    let json: Value = serde_json::from_slice(&wake_body).expect("listen JSON");
    assert_eq!(wake_status, StatusCode::OK, "{json}");
    assert_eq!(json["tool"], json!("play_live_radio"), "{json}");
    assert_eq!(json["result"]["station_id"], json!("bbc_radio_fourfm"), "{json}");
    assert_eq!(wake_status, cli_status);
    assert_eq!(
        String::from_utf8_lossy(&wake_body),
        String::from_utf8_lossy(&cli_body),
        "wakeword and cli envelopes must be identical"
    );
}

/// A `/listen` turn that resolves to a tool call (the station claim) speaks
/// no teaching backstop: the success path never voices the no-route line.
// spec: speech-understanding/tool-call-turns-are-unaffected
#[tokio::test]
async fn listen_tool_call_turn_speaks_no_teaching_backstop() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

    let (status, body, spoken) = transcript_turn_speaking("play Radio 4", "wakeword").await;

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }

    let json: Value = serde_json::from_slice(&body).expect("listen JSON");
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["tool"], json!("play_live_radio"), "{json}");
    let teaching = radiobox_common::help_topics::no_route_teaching();
    assert!(
        !spoken.contains(&teaching),
        "a tool-call turn must not speak the teaching backstop: {spoken:?}"
    );
}

/// The aggregator footer carries no out-of-scope refusal rule, and an
/// out-of-scope utterance the LLM answers with prose lands as a `tool: null`
/// activations row (not a prose refusal outcome).
// spec: speech-understanding/aggregator-footer-does-not-carry-an-out-of-scope-refusal-rule
#[tokio::test]
async fn listen_out_of_scope_utterance_records_a_tool_null_activation() {
    use radiobox_common::skill_prompts::SHARED_FOOTER;
    let footer = SHARED_FOOTER.to_lowercase();
    assert!(
        !footer.contains("clearly outside the supported tools"),
        "footer must not carry the out-of-scope refusal rule: {SHARED_FOOTER}"
    );
    assert!(
        !footer.contains("refuse requests"),
        "footer must not ask the model to refuse requests: {SHARED_FOOTER}"
    );

    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let ollama = spawn_prose_ollama_stub().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let mut cfg = test_config();
    cfg.asr_url = spawn_asr_stub("what is the capital of peru").await;
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();
    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            "radiobox-out-of-scope",
            "RIFFfakeWAVE",
            Some("cli"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }

    let body: Value = serde_json::from_slice(
        &to_bytes(response.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    assert_eq!(body["result"]["state"], json!("no_speech"), "{body}");

    // The activation writer runs fire-and-forget: poll to a bounded deadline.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let record: Value = loop {
        let mut found = None;
        let mut rd = tokio::fs::read_dir(tmp.path()).await.expect("readdir");
        while let Some(e) = rd.next_entry().await.expect("entry") {
            let name = e.file_name().into_string().unwrap();
            if name.ends_with(".json") {
                found = Some(e.path());
            }
        }
        if let Some(path) = found {
            let bytes = tokio::fs::read(&path).await.expect("read json");
            if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
                break v;
            }
        }
        assert!(std::time::Instant::now() < deadline, "no activation record");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert_eq!(record["intent"]["command"], Value::Null, "record: {record}");
    assert_eq!(record["intent"]["via"], json!("none"), "record: {record}");
}

/// Both no-route outcomes (spoken teaching / suppressed silent) carry the
/// distinguishing `no_route_response` attribute on `orch.recv`, while
/// `outcome` stays `no_speech` and `route_path` stays the aggregator
/// fallthrough the turn took.
// spec: speech-understanding/the-two-no-route-outcomes-stay-distinguishable-in-logs
#[tokio::test(flavor = "multi_thread")]
async fn listen_no_route_spans_differ_only_in_no_route_response() {
    let _guard = env_guard();
    let previous = std::env::var("OLLAMA_BASE_URL").ok();
    let ollama = spawn_prose_ollama_stub().await;
    std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

    let mut spans = Vec::new();
    for confidence in ["0.92", "0.55"] {
        let (piper_url, _piper_calls) = spawn_piper_stub().await;
        let mut cfg = test_config();
        cfg.tts_enabled = true;
        cfg.tts_url = piper_url;
        cfg.no_route_wake_confidence = 0.80;
        let app = router(ServerState::new(cfg).expect("server state"));
        test_capture_start();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                app.oneshot(multipart_listen_request(
                    "radiobox-noroute-span-both",
                    "RIFFfakeWAVE",
                    Some("wakeword"),
                    Some("4000"),
                    Some(confidence),
                    Some("hey_jarvis"),
                ))
                .await
                .expect("listen response");
            });
        });
        spans.push(recv_span(&test_capture_take()));
    }

    if let Some(previous) = previous {
        std::env::set_var("OLLAMA_BASE_URL", previous);
    } else {
        std::env::remove_var("OLLAMA_BASE_URL");
    }

    let (teaching, silent) = (&spans[0], &spans[1]);
    assert_eq!(teaching["attrs"]["no_route_response"], json!("teaching"), "{teaching}");
    assert_eq!(silent["attrs"]["no_route_response"], json!("silent"), "{silent}");
    for span in [teaching, silent] {
        assert_eq!(span["attrs"]["outcome"], json!("no_speech"), "{span}");
        assert_eq!(
            span["attrs"]["route_path"],
            json!("aggregator_fallthrough"),
            "{span}"
        );
    }
}
