//! Orchestrator-level tests for the post-driftwatch Spotify auto-resume
//! (`spotify-autoresume-after-driftwatch-restart`). A real `ServerState` +
//! router over a wiremock Spotify (accounts + Web API). Events and listen
//! windows go through the HTTP routes; the resume itself is driven through
//! [`run_autoresume`] with an explicit signal time so the 2 min / 3 min cases
//! need no sleeping.

use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::json;
use tempfile::TempDir;
use tower::util::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{run_autoresume, AutoresumeOutcome};
use crate::config::Config;
use crate::conversation::PlaybackIntent;
use crate::server::ServerState;
use crate::spotify::{Provider, SpotifyClient};

struct Rig {
    state: Arc<ServerState>,
    api: MockServer,
    _accounts: MockServer,
    _dir: TempDir,
}

enum Devices {
    /// Empty for the first `n` lookups, then `Radiobox` is listed.
    ListedAfter(u64),
    Never,
}

async fn rig(devices: Devices) -> Rig {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    let token_path = dir.path().join("spotify-token.json");
    std::fs::write(
        &token_path,
        serde_json::to_string(&json!({
            "refresh_token": "RT",
            "client_id": "test_client_id",
            "obtained_at": 0u64,
            "scopes": "user-modify-playback-state",
        }))
        .unwrap(),
    )
    .unwrap();
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer",
        })))
        .mount(&accounts)
        .await;
    let empty = ResponseTemplate::new(200).set_body_json(json!({ "devices": [] }));
    let listed = ResponseTemplate::new(200).set_body_json(json!({
        "devices": [{"id": "dev-id", "name": "Radiobox", "is_active": false, "type": "Speaker"}]
    }));
    match devices {
        Devices::ListedAfter(n) => {
            if n > 0 {
                Mock::given(method("GET"))
                    .and(path("/v1/me/player/devices"))
                    .respond_with(empty)
                    .up_to_n_times(n)
                    .with_priority(1)
                    .mount(&api)
                    .await;
            }
            Mock::given(method("GET"))
                .and(path("/v1/me/player/devices"))
                .respond_with(listed)
                .with_priority(2)
                .mount(&api)
                .await;
        }
        Devices::Never => {
            Mock::given(method("GET"))
                .and(path("/v1/me/player/devices"))
                .respond_with(empty)
                .mount(&api)
                .await;
        }
    }
    for p in ["/v1/me/player", "/v1/me/player/pause", "/v1/me/player/play"] {
        Mock::given(method("PUT"))
            .and(path(p))
            .respond_with(ResponseTemplate::new(204))
            .mount(&api)
            .await;
    }

    let cfg = Config {
        dry_run: false,
        spotify_token_path: dir.path().join("unused-token.json"),
        reclaim_timeout_ms: 400,
        reclaim_poll_interval_ms: 20,
        // Long enough that no test's listen window is reaped by the watchdog.
        listen_watchdog_ms: 30_000,
        ..Config::test_default()
    };
    let base = ServerState::new(cfg).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    inner.spotify_client = Arc::new(
        SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri()),
    );
    inner.playback.seed_provider_for_test(Provider::Bbc);
    Rig {
        state: Arc::new(inner),
        api,
        _accounts: accounts,
        _dir: dir,
    }
}

impl Rig {
    async fn post(&self, uri: &str, body: serde_json::Value) -> StatusCode {
        let req = Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        crate::http::router(self.state.clone())
            .oneshot(req)
            .await
            .expect("route")
            .status()
    }

    async fn event(&self, event: &str) {
        assert_eq!(
            self.post("/spotify/event", json!({ "event": event })).await,
            StatusCode::OK
        );
    }

    /// Requests the API mock received for `(method, path)`.
    async fn calls(&self, m: &str, p: &str) -> Vec<serde_json::Value> {
        self.api
            .received_requests()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.method.as_str() == m && r.url.path() == p)
            .map(|r| serde_json::from_slice(&r.body).unwrap_or(serde_json::Value::Null))
            .collect()
    }

    async fn transfers(&self) -> Vec<serde_json::Value> {
        self.calls("PUT", "/v1/me/player").await
    }
}

fn ago(d: Duration) -> Instant {
    Instant::now()
        .checked_sub(d)
        .expect("host up longer than the test offset")
}

fn assert_transfer_play_true(transfers: &[serde_json::Value]) {
    assert_eq!(transfers.len(), 1, "exactly one transfer: {transfers:?}");
    assert_eq!(
        transfers[0],
        json!({ "device_ids": ["dev-id"], "play": true }),
        "transfer must target Radiobox with play:true"
    );
}

#[tokio::test]
async fn restarted_event_while_playing_transfers_once_device_is_listed() {
    // Device missing for the first two probes: the transfer must wait for it.
    let rig = rig(Devices::ListedAfter(2)).await;
    rig.event("playing").await;

    let status = rig
        .post(
            "/spotify/event",
            json!({ "event": "restarted", "cause": "driftwatch" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "the POST returns at once");

    let deadline = Instant::now() + Duration::from_secs(3);
    while rig.transfers().await.is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_transfer_play_true(&rig.transfers().await);
    assert!(
        rig.calls("GET", "/v1/me/player/devices").await.len() >= 3,
        "transfer issued only after the device was listed"
    );
}

#[tokio::test]
async fn own_wake_window_pause_does_not_block_resume_and_end_of_listen_still_resumes() {
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;

    // Wake: the orchestrator pauses Spotify itself; librespot echoes `paused`.
    assert_eq!(
        rig.post("/listening/start", json!({})).await,
        StatusCode::OK
    );
    assert_eq!(rig.calls("PUT", "/v1/me/player/pause").await.len(), 1);
    rig.event("paused").await;

    // End of listen: the owed resume is still issued, intent back to Playing.
    assert_eq!(
        rig.post("/listening/cancel", json!({})).await,
        StatusCode::OK
    );
    assert_eq!(
        rig.calls("PUT", "/v1/me/player/play").await.len(),
        1,
        "end-of-listen resume unchanged"
    );
    assert!(matches!(
        rig.state.conversation.intent().await,
        PlaybackIntent::Playing
    ));

    // librespot then dies before reporting `playing`; the driftwatch restarts it.
    let outcome = run_autoresume(&rig.state, Instant::now()).await;
    assert_eq!(outcome, AutoresumeOutcome::Ok);
    assert_transfer_play_true(&rig.transfers().await);
}

#[tokio::test]
async fn app_pause_then_restart_is_skipped_by_the_guard() {
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    // No orchestrator pause preceded this: the user paused from the app.
    rig.event("paused").await;

    let outcome = run_autoresume(&rig.state, Instant::now()).await;
    assert!(
        matches!(outcome, AutoresumeOutcome::SkippedGuard(_)),
        "{outcome:?}"
    );
    assert!(rig.transfers().await.is_empty());
}

#[tokio::test]
async fn app_stop_then_restart_is_skipped_by_the_guard() {
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    rig.event("stopped").await;

    let outcome = run_autoresume(&rig.state, Instant::now()).await;
    assert!(
        matches!(outcome, AutoresumeOutcome::SkippedGuard(_)),
        "{outcome:?}"
    );
    assert!(rig.transfers().await.is_empty());
}

#[tokio::test]
async fn app_pause_three_minutes_ago_is_skipped_by_the_guard() {
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    rig.state
        .spotify_client
        .activity
        .note_event("paused", ago(Duration::from_secs(180)));

    let outcome = run_autoresume(&rig.state, Instant::now()).await;
    assert!(
        matches!(outcome, AutoresumeOutcome::SkippedGuard(_)),
        "{outcome:?}"
    );
    assert!(rig.transfers().await.is_empty());
}

#[tokio::test]
async fn left_playing_more_than_two_minutes_ago_makes_no_call() {
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    // An OWN pause (correlated), 3 min before the signal, never followed by
    // `playing` — not a user pause, but outside the 2 min window.
    let t0 = ago(Duration::from_secs(180));
    let activity = &rig.state.spotify_client.activity;
    activity.note_own_pause(t0);
    activity.note_event("paused", t0 + Duration::from_secs(1));

    let outcome = run_autoresume(&rig.state, Instant::now()).await;
    assert!(
        matches!(outcome, AutoresumeOutcome::SkippedGuard(_)),
        "{outcome:?}"
    );
    assert!(
        rig.api
            .received_requests()
            .await
            .unwrap_or_default()
            .is_empty(),
        "no device lookup and no transfer"
    );
}

#[tokio::test]
async fn left_playing_within_two_minutes_by_own_pause_resumes() {
    // Companion boundary for the 2 min window: 90 s ago still qualifies.
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    let t0 = ago(Duration::from_secs(90));
    let activity = &rig.state.spotify_client.activity;
    activity.note_own_pause(t0);
    activity.note_event("paused", t0 + Duration::from_secs(1));

    assert_eq!(
        run_autoresume(&rig.state, Instant::now()).await,
        AutoresumeOutcome::Ok
    );
    assert_transfer_play_true(&rig.transfers().await);
}

#[tokio::test]
async fn sigkilled_librespot_with_no_event_resumes() {
    // Voice-started Spotify; librespot SIGKILLed so no `paused`/`stopped`
    // ever arrived — state still reads playing.
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.state.playback.switch_provider(Provider::Spotify).await;
    rig.state
        .conversation
        .note_provider_playing(Provider::Spotify)
        .await;

    assert_eq!(
        run_autoresume(&rig.state, Instant::now()).await,
        AutoresumeOutcome::Ok
    );
    assert_transfer_play_true(&rig.transfers().await);
}

#[tokio::test]
async fn voice_pause_then_restart_is_skipped_by_the_guard() {
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    rig.state.conversation.note_user_stopped().await;

    let outcome = run_autoresume(&rig.state, Instant::now()).await;
    assert!(
        matches!(outcome, AutoresumeOutcome::SkippedGuard(_)),
        "{outcome:?}"
    );
    assert!(rig.transfers().await.is_empty());
}

#[tokio::test]
async fn bbc_owning_playback_is_skipped_by_the_guard() {
    // The user moved to BBC (e.g. "play Radio 4" in the turn the restart
    // was deferred behind): no Spotify transfer over it.
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    rig.state.playback.switch_provider(Provider::Bbc).await;
    rig.state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;

    let outcome = run_autoresume(&rig.state, Instant::now()).await;
    assert!(
        matches!(outcome, AutoresumeOutcome::SkippedGuard(_)),
        "{outcome:?}"
    );
    assert!(rig.transfers().await.is_empty());
}

#[tokio::test]
async fn later_playing_event_clears_a_user_pause() {
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    rig.event("paused").await;
    rig.event("playing").await;

    assert_eq!(
        run_autoresume(&rig.state, Instant::now()).await,
        AutoresumeOutcome::Ok
    );
    assert_transfer_play_true(&rig.transfers().await);
}

#[tokio::test]
async fn restart_during_open_listen_window_waits_for_the_window_to_close() {
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    assert_eq!(
        rig.post("/listening/start", json!({})).await,
        StatusCode::OK
    );

    let state = rig.state.clone();
    let task = tokio::spawn(async move { run_autoresume(&state, Instant::now()).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        rig.transfers().await.is_empty(),
        "no transfer while the voice turn owns the listen window"
    );
    assert!(!task.is_finished(), "deferred, not skipped");

    rig.post("/listening/cancel", json!({})).await;
    let outcome = tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .expect("finishes after the window closes")
        .unwrap();
    assert_eq!(outcome, AutoresumeOutcome::Ok);
    assert_transfer_play_true(&rig.transfers().await);
}

#[derive(Clone, Default)]
struct Capture(Arc<StdMutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Serialises the tests that reach the give-up WARN. A tracing callsite
/// registered on another test thread while this module's capture subscriber
/// is being installed can cache `Interest::never` and drop the WARN the
/// capture test asserts on (seen as a flaky "0 WARN" when run together).
static GIVE_UP_WARN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn device_never_relists_gives_up_clears_state_and_warns_once() {
    let _serial = GIVE_UP_WARN.lock().await;
    let rig = rig(Devices::Never).await;
    rig.event("playing").await;

    let buf = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(buf.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .finish();
    let outcome = {
        let _guard = tracing::subscriber::set_default(subscriber);
        run_autoresume(&rig.state, Instant::now()).await
    };

    assert_eq!(outcome, AutoresumeOutcome::DeviceTimeout);
    assert!(rig.transfers().await.is_empty());
    assert!(
        matches!(rig.state.conversation.intent().await, PlaybackIntent::Idle),
        "state cleared to stopped"
    );
    let logs = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    let warns: Vec<&str> = logs.lines().filter(|l| l.contains("WARN")).collect();
    assert_eq!(warns.len(), 1, "exactly one WARN: {logs}");
    assert!(
        warns[0].contains("spotify.autoresume") && warns[0].contains("device_timeout"),
        "{}",
        warns[0]
    );
}

impl Rig {
    /// Wait until the device list has been probed at least `n` times, i.e.
    /// the resume is inside its device wait.
    async fn await_device_probes(&self, n: usize) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.calls("GET", "/v1/me/player/devices").await.len() < n {
            assert!(Instant::now() < deadline, "device wait never started");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

#[tokio::test]
async fn give_up_then_wake_neither_pauses_nor_resumes_spotify() {
    let _serial = GIVE_UP_WARN.lock().await;
    let rig = rig(Devices::Never).await;
    rig.event("playing").await;

    assert_eq!(
        run_autoresume(&rig.state, Instant::now()).await,
        AutoresumeOutcome::DeviceTimeout
    );

    // The next wake: no Spotify pause at start, no resume at end of listen.
    rig.post("/listening/start", json!({})).await;
    rig.post("/listening/cancel", json!({})).await;
    assert!(
        rig.calls("PUT", "/v1/me/player/pause").await.is_empty(),
        "a give-up must stop the next wake from pausing Spotify"
    );
    assert!(rig.calls("PUT", "/v1/me/player/play").await.is_empty());
    assert!(rig.transfers().await.is_empty());
}

#[tokio::test]
async fn listen_window_opened_during_device_wait_defers_the_transfer() {
    // The device is missing for the first probes; a wake lands meanwhile.
    let rig = rig(Devices::ListedAfter(8)).await;
    rig.event("playing").await;

    let state = rig.state.clone();
    let task = tokio::spawn(async move { run_autoresume(&state, Instant::now()).await });
    rig.await_device_probes(1).await;
    assert_eq!(
        rig.post("/listening/start", json!({})).await,
        StatusCode::OK
    );

    // The device relists while the window is open: still no transfer.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(
        rig.calls("GET", "/v1/me/player/devices").await.len() > 8,
        "the device relisted during the window"
    );
    assert!(
        rig.transfers().await.is_empty(),
        "no transfer while the voice turn owns the listen window"
    );
    assert!(!task.is_finished(), "deferred, not skipped");

    // The turn ends with playback still owed: the transfer follows.
    rig.post("/listening/cancel", json!({})).await;
    let outcome = tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .expect("finishes after the window closes")
        .unwrap();
    assert_eq!(outcome, AutoresumeOutcome::Ok);
    assert_transfer_play_true(&rig.transfers().await);
}

#[tokio::test]
async fn bbc_started_during_device_wait_survives_the_give_up() {
    let _serial = GIVE_UP_WARN.lock().await;
    let rig = rig(Devices::Never).await;
    rig.event("playing").await;

    let state = rig.state.clone();
    let task = tokio::spawn(async move { run_autoresume(&state, Instant::now()).await });
    rig.await_device_probes(1).await;
    // "play Radio 4" during the device wait.
    rig.state.playback.switch_provider(Provider::Bbc).await;
    rig.state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;

    assert_eq!(task.await.unwrap(), AutoresumeOutcome::DeviceTimeout);
    assert!(
        matches!(
            rig.state.conversation.intent().await,
            PlaybackIntent::Playing
        ),
        "the give-up must not overwrite the user's newer choice"
    );
    assert_eq!(rig.state.playback.current_provider().await, Provider::Bbc);
}

#[tokio::test]
async fn listen_window_opened_during_device_wait_survives_the_give_up() {
    let _serial = GIVE_UP_WARN.lock().await;
    let rig = rig(Devices::Never).await;
    rig.event("playing").await;

    let state = rig.state.clone();
    let task = tokio::spawn(async move { run_autoresume(&state, Instant::now()).await });
    rig.await_device_probes(1).await;
    rig.post("/listening/start", json!({})).await;

    assert_eq!(task.await.unwrap(), AutoresumeOutcome::DeviceTimeout);
    assert!(
        matches!(
            rig.state.conversation.intent().await,
            PlaybackIntent::ListenDucked { .. }
        ),
        "the window's owed end-of-listen resume must survive the give-up"
    );
    assert_eq!(
        rig.state.playback.current_provider().await,
        Provider::Spotify
    );
}

#[tokio::test]
async fn voice_stop_that_fails_against_the_drifted_device_blocks_the_resume() {
    use radiobox_voice::skill::IntentVia;
    use radiobox_voice::{PlaybackAction, ResolvedCommand, ResolvedPlayable};

    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    rig.post("/listening/start", json!({})).await;

    // librespot is drifted: the Web API has no device to pause.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/pause"))
        .respond_with(ResponseTemplate::new(404))
        .with_priority(1)
        .mount(&rig.api)
        .await;
    let ctx = crate::skills::OrchestratorContext::new(rig.state.clone());
    let stop = ResolvedCommand {
        playable: ResolvedPlayable::Playback(PlaybackAction::Stop),
        heard_text: "stop".to_string(),
    };
    let result =
        crate::skills::playback_control::dispatch_playback(&ctx, &stop, IntentVia::Regex).await;
    assert!(
        result.is_err(),
        "the stop failed against the missing device"
    );
    rig.post("/listening/cancel", json!({})).await;

    let outcome = run_autoresume(&rig.state, Instant::now()).await;
    assert!(
        matches!(outcome, AutoresumeOutcome::SkippedGuard(_)),
        "{outcome:?}"
    );
    assert!(rig.transfers().await.is_empty());
}
