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
use tracing::instrument::WithSubscriber;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{run_autoresume, AutoresumeOutcome};
use crate::config::Config;
use crate::conversation::PlaybackIntent;
use crate::server::ServerState;
use crate::spotify::{Provider, SpotifyClient};

struct Rig {
    state: Arc<ServerState>,
    // `Arc` so the background simulators can clone it and read `received_requests`
    // (wiremock's `MockServer` is not `Clone`).
    api: Arc<MockServer>,
    _accounts: MockServer,
    _dir: TempDir,
}

enum Devices {
    /// Empty for the first `n` lookups, then `Radiobox` is listed.
    ListedAfter(u64),
    Never,
}

async fn rig(devices: Devices) -> Rig {
    rig_with_confirm_ms(
        devices,
        Config::test_default().autoresume_confirm_timeout_ms,
    )
    .await
}

/// A rig whose auto-resume confirm wait is `confirm_ms` long — for tests that
/// act *during* the wait and must not race its timeout.
async fn rig_with_confirm_ms(devices: Devices, confirm_ms: u64) -> Rig {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = Arc::new(MockServer::start().await);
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
                    .mount(&*api)
                    .await;
            }
            Mock::given(method("GET"))
                .and(path("/v1/me/player/devices"))
                .respond_with(listed)
                .with_priority(2)
                .mount(&*api)
                .await;
        }
        Devices::Never => {
            Mock::given(method("GET"))
                .and(path("/v1/me/player/devices"))
                .respond_with(empty)
                .mount(&*api)
                .await;
        }
    }
    for p in ["/v1/me/player", "/v1/me/player/pause", "/v1/me/player/play"] {
        Mock::given(method("PUT"))
            .and(path(p))
            .respond_with(ResponseTemplate::new(204))
            .mount(&*api)
            .await;
    }

    let cfg = Config {
        dry_run: false,
        spotify_token_path: dir.path().join("unused-token.json"),
        reclaim_timeout_ms: 400,
        reclaim_poll_interval_ms: 20,
        // Long enough that no test's listen window is reaped by the watchdog.
        listen_watchdog_ms: 30_000,
        autoresume_confirm_timeout_ms: confirm_ms,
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

    /// The resume retry: `PUT /v1/me/player/play?device_id=<id>` (no body).
    async fn retries(&self) -> Vec<serde_json::Value> {
        self.calls("PUT", "/v1/me/player/play").await
    }

    /// Emulate librespot reacting to the auto-resume transfer with `playing`.
    fn librespot_responds_playing(&self) -> tokio::task::JoinHandle<()> {
        self.librespot_on("/v1/me/player", &["playing"])
    }

    /// Emulate librespot only starting playback once a `PUT /v1/me/player/play`
    /// lands (the resume retry, or an end-of-listen unduck).
    fn librespot_plays_after_retry(&self) -> tokio::task::JoinHandle<()> {
        self.librespot_on("/v1/me/player/play", &["playing"])
    }

    /// Emulate librespot: as soon as a `PUT <trigger>` is seen on the wire, POST
    /// each of `events` through the real `/spotify/event` route, in order. No
    /// head-start delay: the event may land before the PUT's response returns,
    /// as it can on the Pi, and the confirm wait must still count it.
    fn librespot_on(
        &self,
        trigger: &'static str,
        events: &'static [&'static str],
    ) -> tokio::task::JoinHandle<()> {
        let state = self.state.clone();
        let api = self.api.clone();
        tokio::spawn(async move {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                let saw = api
                    .received_requests()
                    .await
                    .map(|reqs| {
                        reqs.iter()
                            .any(|r| r.method.as_str() == "PUT" && r.url.path() == trigger)
                    })
                    .unwrap_or(false);
                if saw {
                    for event in events {
                        let req = Request::builder()
                            .method("POST")
                            .uri("/spotify/event")
                            .header("content-type", "application/json")
                            .body(Body::from(json!({ "event": event }).to_string()))
                            .unwrap();
                        let _ = crate::http::router(state.clone()).oneshot(req).await;
                    }
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
    }

    /// Wait until the auto-resume transfer is on the wire.
    async fn await_transfer(&self) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.transfers().await.is_empty() {
            assert!(Instant::now() < deadline, "no transfer within 3 s");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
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

// spec: spotify-connect-drift-recovery/restart-while-playing-resumes-once-the-device-is-listed
#[tokio::test]
async fn restarted_event_while_playing_transfers_once_device_is_listed() {
    // Device missing for the first two probes: the transfer must wait for it.
    let rig = rig(Devices::ListedAfter(2)).await;
    rig.event("playing").await;
    // librespot reacts to the transfer with a `playing` event, confirming it.
    let _sim = rig.librespot_responds_playing();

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

// spec: spotify-connect-drift-recovery/the-orchestrator-s-own-wake-window-pause-does-not-block-the-resume
// spec: audio-duck-on-wake/cancel-after-no-speech-bail-releases-the-duck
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
    // The restart's transfer is confirmed by a `playing` event from the device.
    let _sim = rig.librespot_responds_playing();
    let outcome = run_autoresume(&rig.state, Instant::now()).await;
    assert_eq!(outcome, AutoresumeOutcome::Ok);
    assert_transfer_play_true(&rig.transfers().await);
}

// spec: spotify-connect-drift-recovery/an-app-pause-blocks-the-resume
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

// spec: spotify-connect-drift-recovery/an-app-pause-3-minutes-before-the-restart-blocks-the-resume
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

// spec: spotify-connect-drift-recovery/playback-that-left-playing-more-than-2-minutes-ago-is-not-resumed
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

    let _sim = rig.librespot_responds_playing();
    assert_eq!(
        run_autoresume(&rig.state, Instant::now()).await,
        AutoresumeOutcome::Ok
    );
    assert_transfer_play_true(&rig.transfers().await);
}

// spec: spotify-connect-drift-recovery/a-killed-librespot-that-never-reported-stopping-is-resumed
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

    let _sim = rig.librespot_responds_playing();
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

    let _sim = rig.librespot_responds_playing();
    assert_eq!(
        run_autoresume(&rig.state, Instant::now()).await,
        AutoresumeOutcome::Ok
    );
    assert_transfer_play_true(&rig.transfers().await);
}

// spec: spotify-connect-drift-recovery/a-restart-during-a-voice-turn-waits-for-the-turn
#[tokio::test]
async fn restart_during_open_listen_window_waits_for_the_window_to_close() {
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    // The transfer (after the window closes) is confirmed by a `playing` event.
    let _sim = rig.librespot_responds_playing();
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

impl Capture {
    /// A WARN-level subscriber writing into this capture.
    fn subscriber(&self) -> impl tracing::Subscriber + Send + Sync + 'static {
        tracing_subscriber::fmt()
            .with_writer(self.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .finish()
    }

    /// Exactly one WARN carrying a `spotify.autoresume` marker was captured,
    /// and its marker is `marker`. (A benign-403 transfer logs its own,
    /// unmarked WARN from the client; that one is not a give-up.)
    fn assert_one_give_up_warn(&self, marker: &str) {
        let logs = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
        let warns: Vec<&str> = logs
            .lines()
            .filter(|l| l.contains("WARN") && l.contains("spotify.autoresume="))
            .collect();
        assert_eq!(warns.len(), 1, "exactly one give-up WARN: {logs}");
        let tag = format!("spotify.autoresume=\"{marker}\"");
        assert!(warns[0].contains(&tag), "{}", warns[0]);
    }
}

/// Serialises the tests that reach the give-up WARN. A tracing callsite
/// registered on another test thread while this module's capture subscriber
/// is being installed can cache `Interest::never` and drop the WARN the
/// capture test asserts on (seen as a flaky "0 WARN" when run together).
static GIVE_UP_WARN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

// spec: spotify-connect-drift-recovery/the-device-never-relists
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

// spec: spotify-connect-drift-recovery/the-device-never-relists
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

// spec: spotify-connect-drift-recovery/a-wake-during-the-device-wait-holds-the-transfer
#[tokio::test]
async fn listen_window_opened_during_device_wait_defers_the_transfer() {
    // The device is missing for the first probes; a wake lands meanwhile.
    let rig = rig(Devices::ListedAfter(8)).await;
    rig.event("playing").await;
    // The transfer (after the window closes) is confirmed by a `playing` event.
    let _sim = rig.librespot_responds_playing();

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

// spec: spotify-connect-drift-recovery/a-user-action-during-the-device-wait-survives-the-give-up
#[tokio::test]
async fn bbc_started_during_device_wait_survives_the_give_up() {
    let _serial = GIVE_UP_WARN.lock().await;
    let rig = rig(Devices::Never).await;
    rig.event("playing").await;

    let buf = Capture::default();
    let subscriber = buf.subscriber();
    let state = rig.state.clone();
    let task = tokio::spawn(
        async move { run_autoresume(&state, Instant::now()).await }.with_subscriber(subscriber),
    );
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
    buf.assert_one_give_up_warn("device_timeout");
}

// spec: spotify-connect-drift-recovery/a-user-action-during-the-device-wait-survives-the-give-up
#[tokio::test]
async fn listen_window_opened_during_device_wait_survives_the_give_up() {
    let _serial = GIVE_UP_WARN.lock().await;
    let rig = rig(Devices::Never).await;
    rig.event("playing").await;

    let buf = Capture::default();
    let subscriber = buf.subscriber();
    let state = rig.state.clone();
    let task = tokio::spawn(
        async move { run_autoresume(&state, Instant::now()).await }.with_subscriber(subscriber),
    );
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
    buf.assert_one_give_up_warn("device_timeout");
}

// spec: spotify-connect-drift-recovery/a-failed-voice-stop-still-blocks-the-resume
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
        .mount(&*rig.api)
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

// ── Confirm-playback (librespot-connect-session-drift/02) ────────────────────
//
// A 2xx/403 transfer only means Spotify *accepted* it; playback is confirmed by
// the `playing` event the device emits. These cover the four cases the issue
// calls for: a confirmed transfer needs no retry, an unconfirmed transfer
// retries once (and succeeds / fails), and a benign 403 still triggers the
// confirm + retry.

/// transfer 2xx + a `playing` event → `ok`, with no resume retry issued.
// spec: spotify-connect-drift-recovery/restart-while-playing-resumes-once-the-device-is-listed
#[tokio::test]
async fn transfer_confirmed_by_playing_event_needs_no_retry() {
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    let _sim = rig.librespot_responds_playing();

    assert_eq!(
        run_autoresume(&rig.state, Instant::now()).await,
        AutoresumeOutcome::Ok
    );
    assert_transfer_play_true(&rig.transfers().await);
    assert!(
        rig.retries().await.is_empty(),
        "a confirmed transfer must not issue a resume retry: {:?}",
        rig.retries().await
    );
}

/// transfer 2xx, no `playing` in the first window → one `/play` retry, then a
/// `playing` event confirms it → `ok`.
#[tokio::test]
async fn unconfirmed_transfer_retries_once_then_confirms() {
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    // No `playing` after the transfer; the retry is what actually plays.
    let _sim = rig.librespot_plays_after_retry();

    assert_eq!(
        run_autoresume(&rig.state, Instant::now()).await,
        AutoresumeOutcome::Ok
    );
    assert_transfer_play_true(&rig.transfers().await);
    let retries = rig.retries().await;
    assert_eq!(retries.len(), 1, "exactly one resume retry: {retries:?}");
    assert_eq!(
        retries[0],
        serde_json::Value::Null,
        "the retry is a body-less resume (Spotify keeps context + position)"
    );
}

/// transfer 2xx, silence, retry, silence → `not_playing` and playback state is
/// cleared to stopped (compare-and-set, like a device timeout).
// spec: spotify-connect-drift-recovery/an-accepted-transfer-that-never-plays-gives-up
#[tokio::test]
async fn unconfirmed_transfer_retries_once_then_stays_not_playing() {
    // Serialised via GIVE_UP_WARN: this reaches the same give-up `warn!`
    // callsite as the device-timeout tests (see the comment on GIVE_UP_WARN).
    let _serial = GIVE_UP_WARN.lock().await;
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    // No `playing` event ever arrives — the 2026-11-04 silent `paused` restore.

    let buf = Capture::default();
    let outcome = {
        let _guard = tracing::subscriber::set_default(buf.subscriber());
        run_autoresume(&rig.state, Instant::now()).await
    };
    assert_eq!(outcome, AutoresumeOutcome::NotPlaying);
    assert_transfer_play_true(&rig.transfers().await);
    assert_eq!(
        rig.retries().await.len(),
        1,
        "exactly one resume retry is issued, then it gives up"
    );
    assert!(
        matches!(rig.state.conversation.intent().await, PlaybackIntent::Idle),
        "playback state cleared to stopped"
    );
    buf.assert_one_give_up_warn("not_playing");
}

/// H1: a benign 403 "Restriction violated" on the transfer is treated as
/// accepted, but with no `playing` event the confirm must still fire the retry.
///
/// Serialised via `GIVE_UP_WARN` like the device-timeout give-up tests: this
/// reaches the same give-up `warn!` callsite, and a concurrent capture
/// subscriber would race its `Interest` (see the comment on `GIVE_UP_WARN`).
/// The `not_playing` marker is the same callsite as `device_never_relists`,
/// which already asserts the give-up WARN; here we assert the outcome + the
/// retry, which is the H1-specific behaviour.
// spec: spotify-connect-drift-recovery/an-accepted-transfer-that-never-plays-gives-up
#[tokio::test]
async fn benign_403_transfer_without_playing_retries() {
    let _serial = GIVE_UP_WARN.lock().await;
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    // Spotify rejects the transfer as a benign 403 (it thinks playback is
    // already active on the session — exactly when the device may be paused).
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(
            ResponseTemplate::new(403)
                .set_body_string(r#"{"error":{"message":"Restriction violated"}}"#),
        )
        .with_priority(1)
        .mount(&*rig.api)
        .await;
    // No `playing` event ever arrives → the retry is issued and it gives up.

    let buf = Capture::default();
    let outcome = {
        let _guard = tracing::subscriber::set_default(buf.subscriber());
        run_autoresume(&rig.state, Instant::now()).await
    };
    assert_eq!(outcome, AutoresumeOutcome::NotPlaying);
    assert_eq!(
        rig.transfers().await.len(),
        1,
        "the 403-benign transfer counts as accepted"
    );
    assert_eq!(
        rig.retries().await.len(),
        1,
        "a retry is issued when no playing confirms the 403-benign transfer"
    );
    assert!(
        matches!(rig.state.conversation.intent().await, PlaybackIntent::Idle),
        "playback state cleared to stopped"
    );
    buf.assert_one_give_up_warn("not_playing");
}

/// The `not_playing` give-up compare-and-sets like `device_timeout`: a BBC
/// play that lands after the resume retry, while the confirm wait is still
/// running, is left in place, and the give-up still logs one WARN.
// spec: spotify-connect-drift-recovery/an-accepted-transfer-that-never-plays-gives-up
#[tokio::test]
async fn bbc_started_after_the_retry_survives_the_not_playing_give_up() {
    let _serial = GIVE_UP_WARN.lock().await;
    // A confirm wait long enough that the BBC switch below lands inside it.
    let rig = rig_with_confirm_ms(Devices::ListedAfter(0), 1_500).await;
    rig.event("playing").await;
    // No `playing` event ever arrives.

    let buf = Capture::default();
    let subscriber = buf.subscriber();
    let state = rig.state.clone();
    let task = tokio::spawn(
        async move { run_autoresume(&state, Instant::now()).await }.with_subscriber(subscriber),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while rig.retries().await.is_empty() {
        assert!(Instant::now() < deadline, "no resume retry within 5 s");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // "play Radio 4" during the retry's confirm wait.
    rig.state.playback.switch_provider(Provider::Bbc).await;
    rig.state
        .conversation
        .note_provider_playing(Provider::Bbc)
        .await;
    assert!(!task.is_finished(), "the BBC play landed before the give-up");

    assert_eq!(task.await.unwrap(), AutoresumeOutcome::NotPlaying);
    assert_eq!(rig.retries().await.len(), 1);
    assert!(
        matches!(
            rig.state.conversation.intent().await,
            PlaybackIntent::Playing
        ),
        "the give-up must not overwrite the user's newer choice"
    );
    assert_eq!(rig.state.playback.current_provider().await, Provider::Bbc);
    buf.assert_one_give_up_warn("not_playing");
}

/// A `playing` that lands while the transfer's HTTP response is still in
/// flight (Spotify slow to acknowledge, librespot quick to load) confirms the
/// resume. The confirm baseline is taken before the transfer is issued, so the
/// event is not missed — missing it sent a retry at an already-playing device
/// and a false `not_playing` cleared the state while music played.
// spec: spotify-connect-drift-recovery/a-playing-that-beats-the-transfer-s-response-confirms-the-resume
#[tokio::test]
async fn playing_before_the_transfer_response_returns_confirms_without_retry() {
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204).set_delay(Duration::from_millis(300)))
        .with_priority(1)
        .mount(&*rig.api)
        .await;
    let _sim = rig.librespot_responds_playing();

    assert_eq!(
        run_autoresume(&rig.state, Instant::now()).await,
        AutoresumeOutcome::Ok
    );
    assert!(
        rig.retries().await.is_empty(),
        "no retry once playing was seen"
    );
}

/// transfer 2xx → librespot restores the track `paused` (the 2026-11-04 shape)
/// → one `/play` retry → `playing` → `ok`. The `paused` is the resume's own
/// echo, not a user pause: it must not block the retry.
// spec: spotify-connect-drift-recovery/a-transfer-restored-paused-is-retried-once-and-confirmed
#[tokio::test]
async fn paused_echo_after_transfer_is_not_a_user_pause_and_the_retry_plays() {
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    let _paused = rig.librespot_on("/v1/me/player", &["paused"]);
    let _plays = rig.librespot_plays_after_retry();

    assert_eq!(
        run_autoresume(&rig.state, Instant::now()).await,
        AutoresumeOutcome::Ok
    );
    assert_eq!(rig.retries().await.len(), 1, "exactly one resume retry");
}

/// The retry's own HTTP result does not decide the outcome: a benign 403 on the
/// retry (Spotify thinks it is already playing) followed by `playing` is `ok`.
#[tokio::test]
async fn retry_rejected_403_but_playing_arrives_is_ok() {
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(
            ResponseTemplate::new(403)
                .set_body_string(r#"{"error":{"message":"Restriction violated"}}"#),
        )
        .with_priority(1)
        .mount(&*rig.api)
        .await;
    let _sim = rig.librespot_plays_after_retry();

    assert_eq!(
        run_autoresume(&rig.state, Instant::now()).await,
        AutoresumeOutcome::Ok
    );
    assert_eq!(rig.retries().await.len(), 1);
}

/// A wake during the confirm wait owns the turn. The user says "stop": when the
/// window closes the guard is re-run, so no retry restarts Spotify over the stop.
// spec: spotify-connect-drift-recovery/a-voice-turn-during-confirmation-owns-the-device
#[tokio::test]
async fn wake_and_voice_stop_during_confirm_wait_issues_no_retry() {
    use radiobox_voice::skill::IntentVia;
    use radiobox_voice::{PlaybackAction, ResolvedCommand, ResolvedPlayable};

    let rig = rig_with_confirm_ms(Devices::ListedAfter(0), 3_000).await;
    rig.event("playing").await;
    // librespot never reports `playing` after the transfer.
    let state = rig.state.clone();
    let task = tokio::spawn(async move { run_autoresume(&state, Instant::now()).await });
    rig.await_transfer().await;

    assert_eq!(
        rig.post("/listening/start", json!({})).await,
        StatusCode::OK
    );
    // A real turn lasts seconds; hold the window across several confirm polls.
    tokio::time::sleep(Duration::from_millis(150)).await;
    let ctx = crate::skills::OrchestratorContext::new(rig.state.clone());
    let stop = ResolvedCommand {
        playable: ResolvedPlayable::Playback(PlaybackAction::Stop),
        heard_text: "stop".to_string(),
    };
    crate::skills::playback_control::dispatch_playback(&ctx, &stop, IntentVia::Regex)
        .await
        .expect("voice stop");
    rig.post("/listening/cancel", json!({})).await;
    let closed_at = Instant::now();

    assert_eq!(
        task.await.unwrap(),
        AutoresumeOutcome::SkippedGuard("user_stopped")
    );
    assert!(
        closed_at.elapsed() < Duration::from_millis(1_500),
        "judged as soon as the window closed, not after waiting out the 3 s confirm"
    );
    assert!(
        rig.retries().await.is_empty(),
        "no resume over the user's stop: {:?}",
        rig.retries().await
    );
}

/// A wake during the confirm wait that ends normally: the end-of-listen unduck
/// is the `/play` that makes librespot report `playing`, which confirms the
/// resume — no extra retry on top of it.
// spec: spotify-connect-drift-recovery/a-voice-turn-during-confirmation-owns-the-device
#[tokio::test]
async fn wake_during_confirm_wait_unduck_playing_confirms() {
    let rig = rig_with_confirm_ms(Devices::ListedAfter(0), 3_000).await;
    rig.event("playing").await;
    let _sim = rig.librespot_plays_after_retry();
    let state = rig.state.clone();
    let task = tokio::spawn(async move { run_autoresume(&state, Instant::now()).await });
    rig.await_transfer().await;

    assert_eq!(
        rig.post("/listening/start", json!({})).await,
        StatusCode::OK
    );
    // Hold the window across several confirm polls so the wait sees it.
    tokio::time::sleep(Duration::from_millis(150)).await;
    rig.post("/listening/cancel", json!({})).await;

    assert_eq!(task.await.unwrap(), AutoresumeOutcome::Ok);
    assert_eq!(
        rig.retries().await.len(),
        1,
        "only the unduck's /play, no retry on top"
    );
}

/// Two overlapping confirm waits (two `restarted` signals): the first to end
/// must not end the other's window, or the other's `paused` echo becomes a user
/// pause that blocks the next resume.
#[test]
fn overlapping_confirmations_keep_the_echo_gate_until_the_last_ends() {
    let activity = super::PlayerActivity::default();
    let a = activity.confirmation();
    let b = activity.confirmation();
    drop(a);
    let now = Instant::now();
    activity.note_event("paused", now);
    assert_eq!(activity.blocked(now), None, "echo inside B's window");
    drop(b);
    activity.note_event("paused", now);
    assert_eq!(
        activity.blocked(now),
        Some("user_paused"),
        "after the last window a paused is a user pause again"
    );
}

/// A voice turn that outlasts the confirm wait: the retry must not be sent
/// while the window is open (it would start music over the turn). Once the
/// window closes, the unduck's `playing` confirms the resume.
// spec: spotify-connect-drift-recovery/a-voice-turn-during-confirmation-owns-the-device
#[tokio::test]
async fn no_retry_while_a_wake_window_outlasts_the_confirm_wait() {
    let rig = rig(Devices::ListedAfter(0)).await; // 300 ms confirm
    rig.event("playing").await;
    let state = rig.state.clone();
    let task = tokio::spawn(async move { run_autoresume(&state, Instant::now()).await });
    rig.await_transfer().await;

    assert_eq!(rig.post("/listening/start", json!({})).await, StatusCode::OK);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(
        rig.retries().await.is_empty(),
        "no /play while the voice turn holds the window"
    );

    let _sim = rig.librespot_plays_after_retry();
    rig.post("/listening/cancel", json!({})).await;
    assert_eq!(task.await.unwrap(), AutoresumeOutcome::Ok);
    assert_eq!(rig.retries().await.len(), 1, "only the unduck's /play");
}

/// The conditions are re-applied before the retry even with no listen window:
/// BBC started (by a non-voice path) during the first confirm wait, so the
/// retry must not start Spotify over it.
#[tokio::test]
async fn provider_change_during_confirm_wait_skips_the_retry() {
    let rig = rig(Devices::ListedAfter(0)).await;
    rig.event("playing").await;
    let state = rig.state.clone();
    let task = tokio::spawn(async move { run_autoresume(&state, Instant::now()).await });
    rig.await_transfer().await;
    rig.state.playback.switch_provider(Provider::Bbc).await;

    assert_eq!(
        task.await.unwrap(),
        AutoresumeOutcome::SkippedGuard("provider_not_spotify")
    );
    assert!(rig.retries().await.is_empty(), "no retry over BBC");
}
