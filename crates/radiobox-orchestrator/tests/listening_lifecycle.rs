//! Integration tests for the `/listening/start` + `/listening/cancel` +
//! watchdog lifecycle introduced by `playback-intent-state-machine`.
//!
//! Spins up a real orchestrator over a stub resolver that counts
//! `/pause` and `/unpause` calls, so we can assert the end-of-listen
//! resume policy at the HTTP boundary.

mod http_common;

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::playback_intent::PlaybackIntent;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::Provider;
use serde_json::{json, Value};
use tower::util::ServiceExt;

#[derive(Clone, Default)]
struct ResolverCounts {
    pause: Arc<Mutex<u32>>,
    unpause: Arc<Mutex<u32>>,
}

impl ResolverCounts {
    fn pause(&self) -> u32 {
        *self.pause.lock().unwrap()
    }
    fn unpause(&self) -> u32 {
        *self.unpause.lock().unwrap()
    }
}

async fn spawn_pause_unpause_resolver() -> (TestServer, ResolverCounts) {
    let counts = ResolverCounts::default();
    let pause_counts = counts.clone();
    let unpause_counts = counts.clone();

    let router = Router::new()
        .route(
            "/pause",
            post(move || {
                let counts = pause_counts.clone();
                async move {
                    *counts.pause.lock().unwrap() += 1;
                    (
                        StatusCode::OK,
                        Json(json!({ "state": "paused", "title": "Radio 4" })),
                    )
                }
            }),
        )
        .route(
            "/unpause",
            post(move || {
                let counts = unpause_counts.clone();
                async move {
                    *counts.unpause.lock().unwrap() += 1;
                    (StatusCode::OK, Json(json!({ "state": "playing" })))
                }
            }),
        );

    (spawn_server(router).await, counts)
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .expect("read body");
    serde_json::from_slice(&bytes).expect("parse json")
}

fn post_empty(path: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(path)
        .body(Body::empty())
        .expect("build request")
}

#[tokio::test]
async fn listening_start_returns_token_and_ducks_when_playing() {
    let (resolver, counts) = spawn_pause_unpause_resolver().await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    let state = ServerState::new(cfg).expect("server state");
    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;

    let app = router(state.clone());
    let response = app
        .clone()
        .oneshot(post_empty("/listening/start"))
        .await
        .expect("listening/start");
    assert_eq!(response.status(), StatusCode::OK);

    let body = body_json(response).await;
    let token = body["result"]["listen_token"]
        .as_u64()
        .expect("response carries listen_token");
    assert!(token > 0);
    assert_eq!(state.conversation.current().await, Some(token));
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));
    assert_eq!(
        counts.pause(),
        1,
        "BBC pause should fire on listening/start"
    );
}

#[tokio::test]
async fn listening_start_skips_the_pause_for_living_room_content() {
    // pipewire-airplay-zones (task 4.13 follow-up): the living-room speaker is
    // in another room — it neither drowns the kitchen mic (XVF hardware AEC)
    // nor needs pausing for capture. Pausing it is actively harmful: the
    // resolver's AirPlay session follows content, so a wake-pause tears the
    // session down and rebuilds it cold (~30 s of silence per wake, observed
    // live on the Pi 2026-06-11). The wake duck/pause is kitchen-only.
    let counts = ResolverCounts::default();
    let pause_counts = counts.clone();
    let stub = Router::new()
        .route(
            "/pause",
            post(move || {
                let counts = pause_counts.clone();
                async move {
                    *counts.pause.lock().unwrap() += 1;
                    (
                        StatusCode::OK,
                        Json(json!({ "state": "paused", "title": "Radio 4" })),
                    )
                }
            }),
        )
        .route(
            "/output/zone",
            get(|| async {
                Json(json!({ "zone": "living_room", "preference": "living_room", "active": true }))
            }),
        );
    let resolver = spawn_server(stub).await;

    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    let state = ServerState::new(cfg).expect("server state");
    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;

    let app = router(state.clone());
    let response = app
        .oneshot(post_empty("/listening/start"))
        .await
        .expect("listening/start");
    assert_eq!(response.status(), StatusCode::OK);

    let body = body_json(response).await;
    assert_eq!(body["result"]["paused"], false);
    assert_eq!(body["result"]["zone"], "living_room");
    assert!(body["result"]["listen_token"].as_u64().is_some());
    assert_eq!(
        counts.pause(),
        0,
        "living-room content must not be paused for a wake"
    );
}

#[tokio::test]
async fn listening_start_when_idle_leaves_intent_unchanged() {
    let (resolver, _counts) = spawn_pause_unpause_resolver().await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    let state = ServerState::new(cfg).expect("server state");

    // Idle — nothing was playing, so the duck is a no-op for intent.
    let app = router(state.clone());
    let response = app
        .oneshot(post_empty("/listening/start"))
        .await
        .expect("listening/start");
    assert_eq!(response.status(), StatusCode::OK);
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::Idle
    ));
}

// spec: audio-duck-on-wake/cancel-after-no-speech-bail-releases-the-duck
#[tokio::test]
async fn listening_cancel_after_duck_resumes_and_transitions_to_playing() {
    let (resolver, counts) = spawn_pause_unpause_resolver().await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    let state = ServerState::new(cfg).expect("server state");
    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;

    let app = router(state.clone());

    // /listening/start
    let start_resp = app
        .clone()
        .oneshot(post_empty("/listening/start"))
        .await
        .expect("listening/start");
    let start_body = body_json(start_resp).await;
    let token = start_body["result"]["listen_token"].as_u64().unwrap();

    // /listening/cancel with the captured token
    let cancel_req = Request::builder()
        .method("POST")
        .uri("/listening/cancel")
        .header("content-type", "application/json")
        .body(Body::from(format!(r#"{{"token":{token}}}"#)))
        .unwrap();
    let cancel_resp = app
        .clone()
        .oneshot(cancel_req)
        .await
        .expect("listening/cancel");
    assert_eq!(cancel_resp.status(), StatusCode::OK);

    assert_eq!(counts.unpause(), 1, "cancel should trigger one unpause");
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::Playing
    ));
    assert_eq!(state.conversation.current().await, None);

    // Second cancel for the same window is a 200 no-op.
    let cancel_req2 = Request::builder()
        .method("POST")
        .uri("/listening/cancel")
        .header("content-type", "application/json")
        .body(Body::from(format!(r#"{{"token":{token}}}"#)))
        .unwrap();
    let cancel_resp2 = app.oneshot(cancel_req2).await.expect("listening/cancel");
    assert_eq!(cancel_resp2.status(), StatusCode::OK);
    assert_eq!(counts.unpause(), 1, "second cancel must not resume again");
}

// spec: audio-duck-on-wake/cancel-when-nothing-was-ducked-is-a-no-op
#[tokio::test]
async fn listening_cancel_when_idle_is_noop() {
    let (resolver, counts) = spawn_pause_unpause_resolver().await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    let state = ServerState::new(cfg).expect("server state");

    let app = router(state.clone());
    let cancel_resp = app
        .oneshot(post_empty("/listening/cancel"))
        .await
        .expect("listening/cancel");
    assert_eq!(cancel_resp.status(), StatusCode::OK);
    assert_eq!(counts.unpause(), 0);
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::Idle
    ));
}

#[tokio::test]
async fn watchdog_fires_when_neither_listen_nor_cancel_arrives() {
    let (resolver, counts) = spawn_pause_unpause_resolver().await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    cfg.listen_watchdog_ms = 100; // short window for the test
    cfg.dry_run = false;
    let state = ServerState::new(cfg).expect("server state");
    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;

    let app = router(state.clone());
    let start_resp = app
        .oneshot(post_empty("/listening/start"))
        .await
        .expect("listening/start");
    assert_eq!(start_resp.status(), StatusCode::OK);
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));

    // Wait past the watchdog window. The watchdog task should fire,
    // invoke end_listen, and resume.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    assert_eq!(counts.unpause(), 1, "watchdog should trigger one unpause");
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::Playing
    ));
    assert_eq!(state.conversation.current().await, None);
}

#[tokio::test]
async fn watchdog_defers_to_a_live_follow_up_window_then_reaps_after_its_deadline() {
    // list-turn-outlives-listen-watchdog: a slow list turn opened its
    // pick-from window after `RADIOBOX_LISTEN_WATCHDOG_MS` had elapsed since
    // /listening/start and the watchdog reaped it 40 ms later, so "the first
    // one" arrived with no window. The watchdog measures abandonment from the
    // last sign of life: a turn still resolving, or a live follow-up window
    // under the same listen token, defers it. The window's own deadline
    // (+ a short grace) is then the backstop, so a held duck still cannot
    // outlive its window.
    let (resolver, counts) = spawn_pause_unpause_resolver().await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    cfg.listen_watchdog_ms = 100; // short watchdog for the test
    let state = ServerState::new(cfg).expect("server state");
    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;

    let app = router(state.clone());
    let start_resp = app
        .oneshot(post_empty("/listening/start"))
        .await
        .expect("listening/start");
    assert_eq!(start_resp.status(), StatusCode::OK);
    let token = state.conversation.current().await.expect("token minted");
    let epoch = state.conversation.epoch().await;

    // The /listen body arrives and the turn starts resolving (what
    // `/listen` ingest does); it then opens a follow-up window whose
    // deadline is well beyond the watchdog period, as a list turn does.
    state
        .conversation
        .begin_resolving("what other episodes are there", epoch)
        .await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(600);
    assert!(
        state
            .conversation
            .open_follow_up(pick_from_clarification(), deadline, epoch)
            .await
    );
    state
        .conversation
        .mark_turn_outcome(
            epoch,
            radiobox_orchestrator::conversation::TurnOutcome::Resolved,
        )
        .await;

    // Several watchdog periods later, still inside the deadline: the window
    // is intact, the listen token is held, and nothing has been resumed.
    tokio::time::sleep(std::time::Duration::from_millis(350)).await;
    assert_eq!(
        counts.unpause(),
        0,
        "watchdog must not resume (end the listen) while a follow-up window is live"
    );
    assert!(
        state.conversation.live_follow_up().await.is_some(),
        "follow-up window must still be live past watchdog_ms"
    );
    assert_eq!(state.conversation.current().await, Some(token));
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));

    // Past the deadline + the watchdog's grace (2 s outside cfg(test)) with
    // no closer of any kind: the backstop fires exactly once.
    tokio::time::sleep(std::time::Duration::from_millis(250 + 2_000 + 500)).await;
    assert_eq!(
        counts.unpause(),
        1,
        "watchdog should end the abandoned window once after deadline + grace"
    );
    assert!(!state.conversation.is_awaiting_follow_up().await);
    assert_eq!(state.conversation.current().await, None);
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::Playing
    ));
}

fn pick_from_clarification() -> radiobox_orchestrator::conversation::Clarification {
    use radiobox_orchestrator::conversation::{Candidate, Clarification, ClarificationKind};
    Clarification {
        skill: "episode_play".to_string(),
        kind: ClarificationKind::PickFrom,
        candidates: vec![
            Candidate {
                id: "ep1".to_string(),
                label: "Episode one".to_string(),
            },
            Candidate {
                id: "ep2".to_string(),
                label: "Episode two".to_string(),
            },
        ],
        original_query: "what other episodes are there".to_string(),
        prompt_spoken: "There are two: episode one, episode two. Which one?".to_string(),
        rounds_used: 0,
        on_dismiss: None,
    }
}

// spec: audio-duck-on-wake/cancel-when-nothing-was-ducked-is-a-no-op
#[tokio::test]
async fn stop_then_listening_cycle_does_not_resume() {
    // Regression: "Jarvis, stop" then any subsequent listen cycle MUST
    // NOT resurrect audio. Pre-change, per-skill `should_unpause_after`
    // on weather/now_playing/etc. caused exactly that bug. Now resume
    // policy is state-aware — UserStopped survives across listen cycles.
    let (resolver, counts) = spawn_pause_unpause_resolver().await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    let state = ServerState::new(cfg).expect("server state");
    // Simulate the prior stop dispatch: stop-shaped skill transitions
    // state to UserStopped.
    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;
    state.conversation.note_user_stopped().await;

    let app = router(state.clone());

    // /listening/start while UserStopped → state stays UserStopped (no
    // transition to ListenDucked).
    let start_resp = app
        .clone()
        .oneshot(post_empty("/listening/start"))
        .await
        .expect("listening/start");
    let start_body = body_json(start_resp).await;
    let token = start_body["result"]["listen_token"].as_u64().unwrap();
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::UserStopped
    ));

    // /listening/cancel runs end_listen → sees UserStopped → no resume.
    let cancel_req = Request::builder()
        .method("POST")
        .uri("/listening/cancel")
        .header("content-type", "application/json")
        .body(Body::from(format!(r#"{{"token":{token}}}"#)))
        .unwrap();
    let cancel_resp = app.oneshot(cancel_req).await.expect("cancel");
    assert_eq!(cancel_resp.status(), StatusCode::OK);

    assert_eq!(
        counts.unpause(),
        0,
        "UserStopped must not resume on end-of-listen"
    );
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::UserStopped
    ));
}

#[tokio::test]
async fn stop_then_watchdog_fire_does_not_resume() {
    // Companion to `stop_then_listening_cycle_does_not_resume`: even
    // when the satellite never POSTs /listen or /listening/cancel and
    // the watchdog has to fire, UserStopped still wins.
    let (resolver, counts) = spawn_pause_unpause_resolver().await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    cfg.listen_watchdog_ms = 100;
    let state = ServerState::new(cfg).expect("server state");
    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;
    state.conversation.note_user_stopped().await;

    let app = router(state.clone());
    let start_resp = app
        .oneshot(post_empty("/listening/start"))
        .await
        .expect("listening/start");
    assert_eq!(start_resp.status(), StatusCode::OK);

    // Wait past the watchdog window — fires end_listen, which sees
    // UserStopped and does nothing.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(counts.unpause(), 0);
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::UserStopped
    ));
}

#[tokio::test]
async fn spotify_event_playing_flips_provider_and_overrides_listen_duck() {
    // task 4.13 follow-up: librespot's `--onevent` hook POSTs `playing` when
    // Spotify (app- or voice-started) takes audio. The orchestrator must mark
    // Spotify as the current provider AND override any active listen duck, so
    // the end-of-listen resume doesn't unpause stale BBC over live Spotify.
    let (resolver, _counts) = spawn_pause_unpause_resolver().await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    let state = ServerState::new(cfg).expect("server state");
    // Start in a BBC listen-duck — the worst case for stale resume.
    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;
    let app = router(state.clone());
    app.clone()
        .oneshot(post_empty("/listening/start"))
        .await
        .expect("listening/start");
    assert!(matches!(
        state.conversation.intent().await,
        PlaybackIntent::ListenDucked { .. }
    ));

    let req = Request::builder()
        .method("POST")
        .uri("/spotify/event")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"event":"playing"}"#))
        .unwrap();
    let resp = app.oneshot(req).await.expect("spotify/event");
    assert_eq!(resp.status(), StatusCode::OK);

    assert_eq!(state.playback.current_provider().await, Provider::Spotify);
    assert!(
        matches!(state.conversation.intent().await, PlaybackIntent::Playing),
        "a playing Spotify event must override the listen duck"
    );
}

#[tokio::test]
async fn spotify_event_paused_is_ignored() {
    // `paused`/`stopped` never change intent or provider: flipping intent on
    // the orchestrator's own wake-window pause would break the end-of-listen
    // resume. They are only recorded for the post-driftwatch auto-resume guard.
    let (resolver, _counts) = spawn_pause_unpause_resolver().await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    let state = ServerState::new(cfg).expect("server state");
    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;

    let app = router(state.clone());
    for event in ["paused", "stopped"] {
        let req = Request::builder()
            .method("POST")
            .uri("/spotify/event")
            .header("content-type", "application/json")
            .body(Body::from(format!(r#"{{"event":"{event}"}}"#)))
            .unwrap();
        let resp = app.clone().oneshot(req).await.expect("spotify/event");
        assert_eq!(resp.status(), StatusCode::OK);
    }
    assert_eq!(
        state.playback.current_provider().await,
        Provider::Bbc,
        "non-playing events must not flip the provider"
    );
}

// spec: audio-duck-on-wake/watchdog-is-cancelled-by-listening-cancel
#[tokio::test]
async fn watchdog_is_cancelled_by_listening_cancel() {
    let (resolver, counts) = spawn_pause_unpause_resolver().await;
    let mut cfg = test_config();
    cfg.resolver_url = resolver.base_url.clone();
    cfg.dry_run = false;
    cfg.listen_watchdog_ms = 100;
    cfg.dry_run = false;
    let state = ServerState::new(cfg).expect("server state");
    state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;

    let app = router(state.clone());
    let start_resp = app
        .clone()
        .oneshot(post_empty("/listening/start"))
        .await
        .expect("listening/start");
    let body = body_json(start_resp).await;
    let token = body["result"]["listen_token"].as_u64().unwrap();

    // Cancel before the watchdog would fire.
    let cancel_req = Request::builder()
        .method("POST")
        .uri("/listening/cancel")
        .header("content-type", "application/json")
        .body(Body::from(format!(r#"{{"token":{token}}}"#)))
        .unwrap();
    app.oneshot(cancel_req).await.expect("cancel");
    assert_eq!(counts.unpause(), 1);

    // Wait past where the watchdog would have fired; unpause count must
    // not increment a second time (stale watchdog observes token mismatch
    // and exits).
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(
        counts.unpause(),
        1,
        "watchdog must not duplicate the cancel"
    );
}
