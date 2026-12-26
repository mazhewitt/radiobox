//! `keys_refused` through the real `/spotify/event` route, with Piper and the
//! satellite mocked: what the kitchen hears, and when it must hear nothing.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tempfile::TempDir;
use tower::util::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{announce_refusal, RefusalOutcome, KEYS_REFUSED_TEXT};
use crate::config::Config;
use crate::server::ServerState;
use crate::spotify::Provider;

type BoxFuture = std::pin::Pin<Box<dyn std::future::Future<Output = RefusalOutcome> + Send>>;

struct Rig {
    state: Arc<ServerState>,
    piper: MockServer,
    _satellite: MockServer,
    _dir: TempDir,
}

async fn rig() -> Rig {
    let dir = TempDir::new().unwrap();
    let piper = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/speak"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true, "duration_ms": 1, "audio_out": "default",
            "voice": "test", "chars": 1,
        })))
        .mount(&piper)
        .await;
    let satellite = MockServer::start().await;
    let cfg = Config {
        dry_run: false,
        tts_enabled: true,
        tts_url: piper.uri(),
        satellite_url: satellite.uri(),
        // No token file: a listen window's Spotify pause/resume fails locally.
        spotify_token_path: dir.path().join("no-token.json"),
        reclaim_poll_interval_ms: 10,
        listen_watchdog_ms: 30_000,
        ..Config::test_default()
    };
    let state = ServerState::new(cfg).expect("state");
    state.set_warmup_lead_in_enabled(true);
    Rig {
        state,
        piper,
        _satellite: satellite,
        _dir: dir,
    }
}

impl Rig {
    async fn post(&self, uri: &str, body: Value) {
        let req = Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let status = crate::http::router(self.state.clone())
            .oneshot(req)
            .await
            .expect("route")
            .status();
        assert_eq!(status, StatusCode::OK);
    }

    async fn spoken(&self) -> Vec<Value> {
        self.piper
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect()
    }

    /// Open a listen window and start the announcement. One poll takes it to
    /// its wait for that window; it is returned still waiting.
    async fn announce_into_open_window(&self) -> BoxFuture {
        self.post("/spotify/event", json!({ "event": "playing" }))
            .await;
        self.post("/listening/start", json!({})).await;
        let state = self.state.clone();
        let mut announcing: BoxFuture = Box::pin(async move { announce_refusal(&state).await });
        tokio::select! {
            biased;
            outcome = &mut announcing => panic!("did not wait for the window: {outcome:?}"),
            () = std::future::ready(()) => {}
        }
        assert!(self.spoken().await.is_empty(), "spoke over an open window");
        announcing
    }
}

// spec-pending (link on archive of announce-spotify-key-refusals): spotify-connect-drift-recovery/every-track-is-refused
#[tokio::test]
async fn keys_refused_event_is_spoken_with_a_speaker_warm_up() {
    let rig = rig().await;
    rig.post("/spotify/event", json!({ "event": "playing" }))
        .await;
    rig.post(
        "/spotify/event",
        json!({ "event": "keys_refused", "cause": "driftwatch" }),
    )
    .await;

    let deadline = Instant::now() + Duration::from_secs(3);
    while rig.spoken().await.is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let spoken = rig.spoken().await;
    assert_eq!(spoken.len(), 1, "{spoken:?}");
    assert_eq!(spoken[0]["text"], KEYS_REFUSED_TEXT);
    // Nobody said the wake word, so the amp may be asleep.
    assert_eq!(spoken[0]["warmup_lead_in"], true);
}

// spec-pending (link on archive of announce-spotify-key-refusals): spotify-connect-drift-recovery/spotify-was-started-from-the-phone-app
#[tokio::test]
async fn is_spoken_for_app_started_spotify_radiobox_does_not_know_about() {
    // librespot sends no `playing` event for a refused track, so after an
    // earlier voice stop the state still says "stopped, provider BBC".
    let rig = rig().await;
    rig.state.conversation.note_user_stopped().await;
    assert_eq!(announce_refusal(&rig.state).await, RefusalOutcome::Spoken);
    assert_eq!(rig.spoken().await.len(), 1);
}

// spec-pending (link on archive of announce-spotify-key-refusals): spotify-connect-drift-recovery/somebody-is-talking-to-radiobox
#[tokio::test]
async fn waits_for_an_open_listen_window_then_speaks() {
    let rig = rig().await;
    let announcing = rig.announce_into_open_window().await;
    rig.post("/listening/cancel", json!({})).await;
    assert_eq!(announcing.await, RefusalOutcome::Spoken);
    assert_eq!(rig.spoken().await.len(), 1);
}

// spec-pending (link on archive of announce-spotify-key-refusals): spotify-connect-drift-recovery/somebody-is-talking-to-radiobox
#[tokio::test]
async fn stays_quiet_when_the_turn_it_waited_for_stopped_spotify() {
    let rig = rig().await;
    let announcing = rig.announce_into_open_window().await;
    rig.state.conversation.note_user_stopped().await;
    rig.post("/listening/cancel", json!({})).await;
    assert!(matches!(announcing.await, RefusalOutcome::Skipped(_)));
    assert!(rig.spoken().await.is_empty());
}

// spec-pending (link on archive of announce-spotify-key-refusals): spotify-connect-drift-recovery/somebody-is-talking-to-radiobox
#[tokio::test]
async fn stays_quiet_when_the_turn_it_waited_for_switched_to_the_radio() {
    let rig = rig().await;
    let announcing = rig.announce_into_open_window().await;
    rig.state.playback.switch_provider(Provider::Bbc).await;
    rig.state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;
    rig.post("/listening/cancel", json!({})).await;
    assert!(matches!(announcing.await, RefusalOutcome::Skipped(_)));
    assert!(rig.spoken().await.is_empty());
}
