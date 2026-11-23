//! MCP contract — /say and /listen TTS interactions
//! (confirmation, error, concurrent join with resolver).

mod mcp_contract_common;

use axum::http::StatusCode;
use serde_json::{json, Value};

use mcp_contract_common::{
    event_log, events, json_post, lock_env, multipart_listen_with_source,
    spawn_conditional_voice_resolver_stub, spawn_ollama_prose_stub, spawn_ollama_tool_stub,
    spawn_orchestrator_with_options, spawn_tts_stub, spawn_voice_resolver_stub, EnvGuard,
};

// spec: speech-understanding/spoken-confirmation-is-orchestrator-behavior-not-speech-understanding-behavior
#[tokio::test]
async fn say_play_speaks_concurrently_with_resolver_and_attaches_tts_diagnostic() {
    let _guard = lock_env();

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::OK).await;
    let resolver = spawn_voice_resolver_stub(log.clone()).await;
    let ollama = spawn_ollama_tool_stub(
        "play_live_radio",
        json!({ "station": "Radio 4", "heard_text": "play radio 4" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        false,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/say",
        json!({ "text": "play Radio 4" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], Value::Bool(true));
    assert_eq!(body["tool"], Value::String("play_live_radio".to_string()));
    let result = body["result"].as_object().expect("result object");
    assert!(!result.contains_key("stream_url"));
    assert_eq!(
        result.get("state"),
        Some(&Value::String("playing".to_string()))
    );
    assert_eq!(body["result"]["tts"]["attempted"], Value::Bool(true));
    assert_eq!(body["result"]["tts"]["success"], Value::Bool(true));
    // After concurrent-canned-confirm: TTS confirm and resolver /play run via
    // tokio::join!, so the wire ordering is non-deterministic. Assert that
    // both events occurred (the spec only requires `max(tts, resolve)` wall-
    // clock and both arms running to completion).
    let mut got = events(&log);
    got.sort();
    assert_eq!(
        got,
        vec![
            "resolver:play".to_string(),
            "tts:Playing BBC Radio 4".to_string(),
        ]
    );
}

// spec: spoken-response/playback-succeeds-but-confirmation-fails
#[tokio::test]
async fn say_tts_failure_is_diagnostic_not_command_failure() {
    let _guard = lock_env();

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::INTERNAL_SERVER_ERROR).await;
    let resolver = spawn_voice_resolver_stub(log.clone()).await;
    let ollama = spawn_ollama_tool_stub(
        "play_live_radio",
        json!({ "station": "Radio 4", "heard_text": "play radio 4" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        false,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/say",
        json!({ "text": "play Radio 4" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], Value::Bool(true));
    assert_eq!(
        body["result"]["state"],
        Value::String("playing".to_string())
    );
    assert_eq!(body["result"]["tts"]["attempted"], Value::Bool(true));
    assert_eq!(body["result"]["tts"]["success"], Value::Bool(false));
    assert_eq!(
        body["result"]["tts"]["error"]["kind"],
        Value::String("playback_failed".to_string())
    );
    // Concurrent execution via tokio::join! — order is non-deterministic.
    let mut got = events(&log);
    got.sort();
    assert_eq!(
        got,
        vec![
            "resolver:play".to_string(),
            "tts:Playing BBC Radio 4".to_string(),
        ]
    );
}

// spec: speech-understanding/tool-identified-but-entity-cannot-be-resolved
#[tokio::test]
async fn say_post_action_and_typed_error_paths_speak_when_enabled() {
    let _guard = lock_env();

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::OK).await;
    let resolver = spawn_voice_resolver_stub(log.clone()).await;
    // Post-action vehicle: `now_playing` is a non-playback tool that reads
    // the resolver first and speaks afterwards (it replaced the retired
    // `search_bbc_sounds`, `.scratch/bbc-search-endpoint-missing/01`).
    let ollama = spawn_ollama_tool_stub(
        "now_playing",
        json!({ "heard_text": "what's playing" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        false,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/say",
        json!({ "text": "what's playing" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["tool"], Value::String("now_playing".to_string()));
    assert!(body["result"].get("stream_url").is_none());
    assert_eq!(body["result"]["tts"]["success"], Value::Bool(true));
    assert_eq!(
        events(&log),
        vec![
            "resolver:state".to_string(),
            "tts:Now playing Radio 4".to_string()
        ]
    );
    drop(env);

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::OK).await;
    let resolver = spawn_voice_resolver_stub(log.clone()).await;
    let ollama = spawn_ollama_tool_stub(
        "play_live_radio",
        json!({ "station": "Station Xyzzy", "heard_text": "play station xyzzy" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        false,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/say",
        json!({ "text": "play Station Xyzzy" }),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["ok"], Value::Bool(false));
    assert_eq!(
        body["error"]["kind"],
        Value::String("unknown_entity".to_string())
    );
    let message = body["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("Station Xyzzy") && message.contains("play station xyzzy"),
        "unknown_entity message must carry the unresolved name and heard_text: {body}"
    );
    assert_eq!(body["tool"], Value::String("play_live_radio".to_string()));
    assert_eq!(body["result"]["tts"]["success"], Value::Bool(true));
    assert_eq!(
        events(&log),
        vec!["tts:Sorry, I could not find that BBC audio.".to_string()]
    );
}

/// `audible-no-route-feedback`: a wakeword no-route turn that omits
/// `wake_confidence` (older satellite / this helper sends none) fails open and
/// speaks, rather than the old blanket suppression. Low-confidence suppression
/// and confident-speaks are covered in `http_listen.rs`. The spoken wording is
/// the capability-teaching backstop since
/// `.scratch/voice-help/04-no-route-teaching-backstop.md`.
// spec: speech-understanding/missing-wake-confidence-fails-open
#[tokio::test]
async fn listen_wakeword_no_toolcall_missing_confidence_speaks_the_teaching_line() {
    let _guard = lock_env();

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::OK).await;
    let resolver = spawn_voice_resolver_stub(log.clone()).await;
    let ollama = spawn_ollama_prose_stub("Sorry, I didn\'t understand that.").await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        true,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) =
        multipart_listen_with_source(&orchestrator.base_url, b"RIFFfakeWAVE", "wakeword").await;

    // No-route is a graceful non-event: 200 OK, ok:false, no error body.
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], Value::Bool(false));
    assert_eq!(body["tool"], Value::Null);
    assert_eq!(body["error"], Value::Null);
    assert_eq!(
        body["result"]["state"],
        Value::String("no_speech".to_string())
    );
    // Fail-open: the teaching backstop is spoken via Piper (not the generic
    // error phrase).
    assert_eq!(body["result"]["tts"]["success"], Value::Bool(true));
    assert_eq!(
        events(&log),
        vec![format!(
            "tts:{}",
            radiobox_common::help_topics::no_route_teaching()
        )]
    );
}

/// 1.1 Programme(_) failure: no optimistic TTS, safe error speech, 404 unknown_entity
#[tokio::test]
async fn say_programme_failure_speaks_error_not_confirmation() {
    let _guard = lock_env();

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::OK).await;
    let resolver =
        spawn_conditional_voice_resolver_stub(log.clone(), "Unknown Programme".to_string()).await;
    let ollama = spawn_ollama_tool_stub(
        "play_audio",
        json!({ "name": "Unknown Programme", "heard_text": "play unknown programme" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        false,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/say",
        json!({ "text": "play unknown programme" }),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["ok"], Value::Bool(false));
    assert_eq!(
        body["error"]["kind"],
        Value::String("unknown_entity".to_string())
    );
    assert_eq!(body["tool"], Value::String("play_audio".to_string()));
    assert_eq!(body["result"]["tts"]["attempted"], Value::Bool(true));
    assert_eq!(body["result"]["tts"]["success"], Value::Bool(true));
    assert!(body["result"].get("tts_attempts").is_none());
    assert_eq!(
        events(&log),
        vec![
            "resolver:play:Unknown Programme".to_string(),
            "tts:Sorry, I could not find that BBC audio.".to_string()
        ]
    );
}

/// 1.2 Optimistic live-radio failure: confirmation + error TTS, both diagnostics present
// spec: spoken-response/voice-failure-still-speaks-a-safe-error-after-a-prior-confirmation-attempt
// spec: spoken-response/command-fails-after-a-prior-confirmation-attempt-and-reports-both-tts-attempts
#[tokio::test]
async fn say_live_radio_failure_speaks_both_confirmation_and_error() {
    let _guard = lock_env();

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::OK).await;
    let resolver =
        spawn_conditional_voice_resolver_stub(log.clone(), "bbc_radio_fourfm".to_string()).await;
    let ollama = spawn_ollama_tool_stub(
        "play_live_radio",
        json!({ "station": "bbc_radio_fourfm", "heard_text": "play bbc radio 4" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        false,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/say",
        json!({ "text": "play BBC Radio 4" }),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["ok"], Value::Bool(false));
    assert_eq!(
        body["error"]["kind"],
        Value::String("unknown_entity".to_string())
    );
    assert_eq!(body["tool"], Value::String("play_live_radio".to_string()));
    assert_eq!(body["result"]["tts"]["attempted"], Value::Bool(true));
    assert_eq!(body["result"]["tts"]["success"], Value::Bool(true));
    assert!(body["result"]["tts_attempts"]["confirmation"]["success"] == Value::Bool(true));
    assert!(body["result"]["tts_attempts"]["error"]["success"] == Value::Bool(true));
    let got = events(&log);
    let error_idx = got
        .iter()
        .position(|e| e == "tts:Sorry, I could not find that BBC audio.")
        .expect("error utterance must be present");
    assert_eq!(
        error_idx,
        got.len() - 1,
        "error utterance must be last: {got:?}"
    );
    let mut prefix: Vec<String> = got[..error_idx].to_vec();
    prefix.sort();
    assert_eq!(
        prefix,
        vec![
            "resolver:play:bbc_radio_fourfm".to_string(),
            "tts:Playing BBC Radio 4".to_string(),
        ]
    );
}

/// 1.3 Backward-compatible: no tts_attempts on single-attempt success
#[tokio::test]
async fn say_success_has_no_tts_attempts_only_tts_diagnostic() {
    let _guard = lock_env();

    let log = event_log();
    let tts = spawn_tts_stub(log.clone(), StatusCode::OK).await;
    let resolver = spawn_voice_resolver_stub(log.clone()).await;
    let ollama = spawn_ollama_tool_stub(
        "play_live_radio",
        json!({ "station": "Radio 4", "heard_text": "play radio 4" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("OLLAMA_BASE_URL", &ollama.base_url);

    let orchestrator = spawn_orchestrator_with_options(
        resolver.base_url.clone(),
        false,
        tts.base_url.clone(),
        true,
    )
    .await;

    let (status, body) = json_post(
        &orchestrator.base_url,
        "/say",
        json!({ "text": "play Radio 4" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], Value::Bool(true));
    assert_eq!(body["result"]["tts"]["success"], Value::Bool(true));
    assert!(body["result"].get("tts_attempts").is_none());
}
