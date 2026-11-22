//! Provider-aware restart dispatch.
//!
//! Implements the shared routing logic for the Restart action.
//! Voice and MCP adapters call `restart(state)` and wrap the
//! structured `RestartOutcome` / `PlaybackOpsError` into their own envelope.

use std::sync::Arc;

use crate::server::ServerState;
use crate::spotify::{Provider, SpotifyError};

use super::PlaybackOpsError;

/// Outcome of a restart dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestartOutcome {
    /// Spotify track seeked to position 0.
    SpotifyOk,
    /// BBC on-demand episode seeked to absolute position 0.
    BbcOnDemandOk,
    /// BBC live radio rewound to the start of the currently airing programme.
    /// `rewound_s` is the distance actually rewound; `fell_short` is true when
    /// the resolver clamped to the oldest point of its rewind window, more than
    /// 1 s short of the programme start.
    BbcLiveOk {
        rewound_s: u32,
        programme_title: String,
        fell_short: bool,
    },
    /// Idle, stopped, or seek returned NoActivePlayback/NoActiveLivePlayback.
    NothingPlaying,
    /// Resolver `/state` fetch failed.
    ResolverUnavailable,
    /// Schedule lookup failed for both today AND yesterday.
    ScheduleUnavailable,
    /// Live seek returned `OutOfBuffer` — rewind target is before the
    /// resolver's seekable buffer window.
    RewindOutOfBuffer,
    /// On-demand seek returned `OutOfBuffer` — defensive arm; resolver
    /// returns this for malformed paths on absolute seeks.
    OnDemandSeekFailed,
}

/// Provider-aware restart dispatch.
///
/// Reads `current_provider` from `state` and routes to the appropriate
/// backend. Mirrors `http/playback.rs::dispatch_restart_mcp` exactly.
pub async fn restart(state: &Arc<ServerState>) -> Result<RestartOutcome, PlaybackOpsError> {
    // ── Spotify branch ────────────────────────────────────────────────────────
    if state.playback.current_provider().await == Provider::Spotify {
        if let Some(reason) = state.spotify_client.is_degraded().await {
            return Err(PlaybackOpsError::SpotifyUnauthorised(reason));
        }
        return match state.spotify_client.restart_track().await {
            Ok(()) => Ok(RestartOutcome::SpotifyOk),
            Err(SpotifyError::NoActiveSession) => Err(PlaybackOpsError::SpotifyNoActiveSession),
            Err(other) => Err(PlaybackOpsError::SpotifyRestartFailed(format!("{other}"))),
        };
    }

    // ── BBC branch ────────────────────────────────────────────────────────────
    let resolver_state = match crate::resolve::playback_state(&state.config).await {
        Ok(v) => v,
        Err(err) => {
            tracing::warn!(
                target: "playback_control",
                error = %err,
                "resolver state fetch failed during restart"
            );
            return Ok(RestartOutcome::ResolverUnavailable);
        }
    };

    let state_str = resolver_state
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or("idle");
    if matches!(state_str, "idle" | "stopped") {
        return Ok(RestartOutcome::NothingPlaying);
    }

    let station_id = resolver_state
        .get("stationId")
        .and_then(|v| v.as_str())
        .map(String::from);

    if station_id.is_none() {
        // BBC on-demand → absolute seek to 0.
        use crate::resolve::{seek, SeekMode, SeekOutcome};
        return match seek(&state.config, 0, SeekMode::Absolute).await {
            Ok(SeekOutcome::Ok { .. }) => Ok(RestartOutcome::BbcOnDemandOk),
            Ok(SeekOutcome::NoActivePlayback) | Ok(SeekOutcome::NoActiveLivePlayback) => {
                Ok(RestartOutcome::NothingPlaying)
            }
            Ok(SeekOutcome::OutOfBuffer { .. }) => Ok(RestartOutcome::OnDemandSeekFailed),
            // Keeps the on-demand "couldn't restart" refusal; log the reason
            // (live-rewind-lands-on-target).
            Ok(SeekOutcome::Failed { message }) => {
                tracing::warn!(target: "playback_control", error = %message, "resolver on-demand restart seek failed");
                Ok(RestartOutcome::OnDemandSeekFailed)
            }
            Err(err) => Err(PlaybackOpsError::ResolverSeekFailed(format!("{err}"))),
        };
    }

    // ── BBC live branch ───────────────────────────────────────────────────────
    restart_bbc_live(state, station_id.unwrap()).await
}

async fn restart_bbc_live(
    state: &Arc<ServerState>,
    station_pid: String,
) -> Result<RestartOutcome, PlaybackOpsError> {
    use crate::resolve::{seek, SeekMode, SeekOutcome};

    let now = chrono::Utc::now();
    let today = now.date_naive();

    // Cache-first read for today's schedule. Two concurrent misses on the same
    // station can both fetch and both write — accepted: writes are idempotent
    // and concurrent restart-on-the-same-station is rare in the single-household
    // deployment. Matches pre-refactor monolithic behavior.
    let cached = {
        let cache = state.schedule_cache.read().await;
        cache.get(&station_pid, today)
    };
    let sched = match cached {
        Some(s) => s,
        None => match crate::resolve::schedule(&state.config, &station_pid, today).await {
            Ok(s) => {
                let mut cache = state.schedule_cache.write().await;
                cache.insert(station_pid.clone(), today, s.clone());
                s
            }
            Err(err) => {
                tracing::warn!(
                    target: "playback_control",
                    station_id = %station_pid,
                    error = %err,
                    "schedule fetch failed"
                );
                return Ok(RestartOutcome::ScheduleUnavailable);
            }
        },
    };

    // Find the currently airing programme.
    let current = sched
        .programmes
        .iter()
        .find(|p| p.start_time <= now && now < p.end_time);

    let programme = match current {
        Some(p) => p.clone(),
        None => {
            // Today's schedule had no match — try yesterday for BBC programmes
            // spanning midnight UTC (e.g. started 23:30, ends 00:30).
            let yesterday = today.pred_opt().unwrap_or(today);
            let cached_yesterday = {
                let cache = state.schedule_cache.read().await;
                cache.get(&station_pid, yesterday)
            };
            let yesterday_sched = match cached_yesterday {
                Some(s) => s,
                None => {
                    match crate::resolve::schedule(&state.config, &station_pid, yesterday).await {
                        Ok(s) => {
                            let mut cache = state.schedule_cache.write().await;
                            cache.insert(station_pid.clone(), yesterday, s.clone());
                            s
                        }
                        Err(_) => {
                            return Ok(RestartOutcome::ScheduleUnavailable);
                        }
                    }
                }
            };
            match yesterday_sched
                .programmes
                .iter()
                .find(|p| p.start_time <= now && now < p.end_time)
            {
                Some(p) => p.clone(),
                None => return Ok(RestartOutcome::ScheduleUnavailable),
            }
        }
    };

    let delta_s = (now - programme.start_time).num_seconds().max(0) as u32;
    let programme_title = programme.title.clone();

    match seek(&state.config, delta_s, SeekMode::RelativeBackFromLive).await {
        Ok(SeekOutcome::Ok { rewound_s, .. }) => {
            // A missing `rewound_s` counts as reaching the start.
            let rewound_s = rewound_s.unwrap_or(delta_s);
            Ok(RestartOutcome::BbcLiveOk {
                rewound_s,
                programme_title,
                fell_short: delta_s.saturating_sub(rewound_s) > 1,
            })
        }
        Ok(SeekOutcome::OutOfBuffer { .. }) => Ok(RestartOutcome::RewindOutOfBuffer),
        // A failed shim swap is a failure, not "can't rewind that far"
        // (live-rewind-lands-on-target).
        Ok(SeekOutcome::Failed { message }) => Err(PlaybackOpsError::ResolverSeekFailed(message)),
        Ok(SeekOutcome::NoActivePlayback) | Ok(SeekOutcome::NoActiveLivePlayback) => {
            Ok(RestartOutcome::NothingPlaying)
        }
        Err(err) => Err(PlaybackOpsError::ResolverSeekFailed(format!("{err}"))),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use tempfile::TempDir;
    use wiremock::matchers::{method, path, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::config::Config;
    use crate::resolve::{Programme, Schedule};
    use crate::server::ServerState;
    use crate::spotify::{Provider, SpotifyClient};

    use super::{restart, PlaybackOpsError, RestartOutcome};

    // ── Test helpers ──────────────────────────────────────────────────────────

    fn test_config() -> Config {
        Config {
            dry_run: false,
            spotify_token_path: std::path::PathBuf::from(
                "/tmp/radiobox-restart-test-no-token.json",
            ),
            ..Config::test_default()
        }
    }

    /// BBC-provider state wired to a wiremock resolver.
    fn state_with_resolver(resolver_url: String) -> Arc<ServerState> {
        let cfg = Config {
            resolver_url,
            ..test_config()
        };
        ServerState::new(cfg).expect("state")
    }

    /// Build a Spotify-provider state wired to wiremock accounts + API servers.
    async fn spotify_state(
        dir: &TempDir,
        accounts: &MockServer,
        api: &MockServer,
    ) -> Arc<ServerState> {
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

        // Token refresh.
        Mock::given(method("POST"))
            .and(path("/api/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT",
                "refresh_token": "RT",
                "expires_in": 3600,
                "token_type": "Bearer",
            })))
            .mount(accounts)
            .await;

        // Device lookup.
        Mock::given(method("GET"))
            .and(path_regex("/v1/me/player/devices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "devices": [{"id": "dev-id", "name": "Radiobox", "is_active": true, "type": "Speaker"}]
            })))
            .mount(api)
            .await;

        let spotify_client = Arc::new(
            SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri()),
        );

        let base = ServerState::new(Config {
            spotify_token_path: std::path::PathBuf::from(
                "/tmp/radiobox-restart-test-no-token.json",
            ),
            ..test_config()
        })
        .expect("state");
        let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
        inner.spotify_client = spotify_client;
        inner.playback.seed_provider_for_test(Provider::Spotify);
        Arc::new(inner)
    }

    /// Pre-populate the schedule cache with a programme covering `now`.
    async fn prepopulate_today_with_current_programme(
        state: &Arc<ServerState>,
        station_id: &str,
        programme_title: &str,
    ) {
        let now = chrono::Utc::now();
        let today = now.date_naive();
        let programme = Programme {
            pid: "m000test".to_string(),
            title: programme_title.to_string(),
            start_time: now - chrono::Duration::minutes(30),
            end_time: now + chrono::Duration::minutes(30),
        };
        let sched = Schedule {
            programmes: vec![programme],
        };
        let mut cache = state.schedule_cache.write().await;
        cache.insert(station_id.to_string(), today, sched);
    }

    /// Mount a wiremock that serves a live-radio `/state` response with `stationId`.
    async fn mount_live_state(resolver: &MockServer, station_id: &str) {
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": station_id,
            })))
            .mount(resolver)
            .await;
    }

    // ── Spotify tests ─────────────────────────────────────────────────────────

    /// 8.5 test 1 — Spotify happy path → SpotifyOk.
    #[tokio::test]
    async fn spotify_ok() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/seek"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&api)
            .await;

        let state = spotify_state(&dir, &accounts, &api).await;
        let outcome = restart(&state).await.expect("should succeed");
        assert_eq!(outcome, RestartOutcome::SpotifyOk);
    }

    /// 8.5 test 2 — degraded Spotify client → SpotifyUnauthorised.
    #[tokio::test]
    async fn spotify_unauthorised() {
        // Missing token file → client is degraded.
        let base = ServerState::new(Config {
            spotify_token_path: std::path::PathBuf::from(
                "/tmp/radiobox-restart-no-such-token.json",
            ),
            ..test_config()
        })
        .expect("state");
        let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other refs"));
        inner.playback.seed_provider_for_test(Provider::Spotify);
        let state = Arc::new(inner);

        let err = restart(&state).await.expect_err("degraded should error");
        assert!(
            matches!(err, PlaybackOpsError::SpotifyUnauthorised(_)),
            "expected SpotifyUnauthorised, got {err:?}"
        );
    }

    /// 8.5 test 3 — Spotify 404 → SpotifyNoActiveSession.
    #[tokio::test]
    async fn spotify_no_active_session() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/seek"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&api)
            .await;

        let state = spotify_state(&dir, &accounts, &api).await;
        let err = restart(&state).await.expect_err("404 should error");
        assert!(
            matches!(err, PlaybackOpsError::SpotifyNoActiveSession),
            "expected SpotifyNoActiveSession, got {err:?}"
        );
    }

    /// 8.5 test 4 — Spotify 500 → SpotifyRestartFailed.
    #[tokio::test]
    async fn spotify_restart_failed_on_5xx() {
        let dir = TempDir::new().unwrap();
        let accounts = MockServer::start().await;
        let api = MockServer::start().await;

        Mock::given(method("PUT"))
            .and(path("/v1/me/player/seek"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal error"))
            .mount(&api)
            .await;

        let state = spotify_state(&dir, &accounts, &api).await;
        let err = restart(&state).await.expect_err("5xx should error");
        assert!(
            matches!(err, PlaybackOpsError::SpotifyRestartFailed(_)),
            "expected SpotifyRestartFailed, got {err:?}"
        );
    }

    // ── BBC resolver-state tests ──────────────────────────────────────────────

    /// 8.5 test 5 — resolver /state fails → ResolverUnavailable.
    #[tokio::test]
    async fn bbc_resolver_state_fails() {
        // Port 1 → connection refused immediately.
        let state = state_with_resolver("http://127.0.0.1:1".to_string());
        let outcome = restart(&state)
            .await
            .expect("should return outcome not Err");
        assert_eq!(outcome, RestartOutcome::ResolverUnavailable);
    }

    /// 8.5 test 6 — resolver returns idle → NothingPlaying.
    #[tokio::test]
    async fn bbc_idle() {
        let resolver = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "state": "idle" })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let outcome = restart(&state).await.expect("idle should return outcome");
        assert_eq!(outcome, RestartOutcome::NothingPlaying);
    }

    // ── BBC on-demand tests ───────────────────────────────────────────────────

    /// Helper: mount /state returning playing+no stationId.
    async fn mount_on_demand_state(resolver: &MockServer) {
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "title": "Desert Island Discs",
            })))
            .mount(resolver)
            .await;
    }

    /// 8.5 test 7 — BBC on-demand, seek ok → BbcOnDemandOk.
    #[tokio::test]
    async fn bbc_on_demand_ok() {
        let resolver = MockServer::start().await;
        mount_on_demand_state(&resolver).await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "position_s": 0,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let outcome = restart(&state).await.expect("on-demand ok should succeed");
        assert_eq!(outcome, RestartOutcome::BbcOnDemandOk);
    }

    /// 8.5 test 8 — BBC on-demand, seek returns OutOfBuffer → OnDemandSeekFailed.
    #[tokio::test]
    async fn bbc_on_demand_seek_out_of_buffer() {
        let resolver = MockServer::start().await;
        mount_on_demand_state(&resolver).await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": false,
                "error": { "buffered_s": 1800 }
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let outcome = restart(&state).await.expect("out-of-buffer is not Err");
        assert_eq!(outcome, RestartOutcome::OnDemandSeekFailed);
    }

    /// 8.5 test 9 — BBC on-demand, seek 500 → Err(ResolverSeekFailed).
    #[tokio::test]
    async fn bbc_on_demand_seek_err() {
        let resolver = MockServer::start().await;
        mount_on_demand_state(&resolver).await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal"))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let err = restart(&state).await.expect_err("seek 500 should error");
        assert!(
            matches!(err, PlaybackOpsError::ResolverSeekFailed(_)),
            "expected ResolverSeekFailed, got {err:?}"
        );
    }

    // ── BBC live tests ────────────────────────────────────────────────────────

    /// 8.5 test 10 — cache pre-populated with today's schedule, seek ok →
    /// BbcLiveOk with correct rewound_s and programme_title.
    #[tokio::test]
    async fn bbc_live_today_schedule_hit_ok() {
        let resolver = MockServer::start().await;
        mount_live_state(&resolver, "bbc_radio_fourfm").await;
        mock_seek_ok_rewound_600(&resolver).await;

        let state = state_with_resolver(resolver.uri());
        prepopulate_today_with_current_programme(&state, "bbc_radio_fourfm", "PM").await;

        let outcome = restart(&state).await.expect("live ok should succeed");
        match outcome {
            RestartOutcome::BbcLiveOk {
                rewound_s,
                programme_title,
                ..
            } => {
                assert_eq!(rewound_s, 600);
                assert_eq!(programme_title, "PM");
            }
            other => panic!("expected BbcLiveOk, got {other:?}"),
        }
    }

    async fn mock_seek_ok_body(resolver: &MockServer, body: serde_json::Value) {
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(resolver)
            .await;
    }

    async fn live_restart_with_seek_body(body: serde_json::Value) -> RestartOutcome {
        let resolver = MockServer::start().await;
        mount_live_state(&resolver, "bbc_radio_fourfm").await;
        mock_seek_ok_body(&resolver, body).await;
        let state = state_with_resolver(resolver.uri());
        // Programme started 30 min ago → requested delta_s ≈ 1800.
        prepopulate_today_with_current_programme(&state, "bbc_radio_fourfm", "PM").await;
        restart(&state).await.expect("live ok should succeed")
    }

    /// The resolver clamped to the oldest point of its snapshot (mpv's float
    /// `duration`, e.g. 600.4 s of 6.4 s segments): the outcome carries the
    /// real distance, floored to whole seconds, and says the rewind fell short.
    // spec: playback/restart-on-bbc-live-when-the-programme-started-before-the-rewind-window
    // spec: live-radio/programme-restart-beyond-the-rewind-window
    #[tokio::test]
    async fn bbc_live_rewind_short_of_programme_start_reports_fell_short() {
        use crate::resolve::contracts::{contract, ContractExt};
        let outcome = live_restart_with_seek_body(
            contract("seek/rewind-from-live").with_field("rewound_s", json!(600.4)),
        )
        .await;
        assert_eq!(
            outcome,
            RestartOutcome::BbcLiveOk {
                rewound_s: 600,
                programme_title: "PM".to_string(),
                fell_short: true,
            }
        );
    }

    /// Reaching the programme start (within the 1 s tolerance) is not short.
    #[tokio::test]
    async fn bbc_live_rewind_reaching_programme_start_is_not_short() {
        use crate::resolve::contracts::{contract, ContractExt};
        let outcome = live_restart_with_seek_body(
            contract("seek/rewind-from-live").with_field("rewound_s", json!(1800)),
        )
        .await;
        assert!(
            matches!(
                outcome,
                RestartOutcome::BbcLiveOk {
                    fell_short: false,
                    ..
                }
            ),
            "got {outcome:?}"
        );
    }

    /// A seek answer without `rewound_s` counts as reaching the start.
    #[tokio::test]
    async fn bbc_live_rewind_without_rewound_s_is_not_short() {
        use crate::resolve::contracts::contract;
        use crate::resolve::contracts::ContractExt;
        let outcome = live_restart_with_seek_body(
            contract("seek/rewind-from-live").without_field("rewound_s"),
        )
        .await;
        match outcome {
            RestartOutcome::BbcLiveOk {
                rewound_s,
                fell_short,
                ..
            } => {
                assert!(!fell_short);
                assert!((1800..=1802).contains(&rewound_s), "rewound_s={rewound_s}");
            }
            other => panic!("expected BbcLiveOk, got {other:?}"),
        }
    }

    async fn mock_seek_ok_rewound_600(resolver: &MockServer) {
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "rewound_s": 600,
            })))
            .mount(resolver)
            .await;
    }

    /// 8.5 test 11 — empty cache, resolver serves schedule, cache populated after call.
    #[tokio::test]
    async fn bbc_live_schedule_miss_today_populates_cache() {
        let now = chrono::Utc::now();
        let today = now.date_naive();
        let prog_start = now - chrono::Duration::minutes(10);
        let prog_end = now + chrono::Duration::minutes(50);

        let resolver = MockServer::start().await;
        mount_live_state(&resolver, "bbc_radio_fourfm").await;

        // Schedule endpoint — must be called exactly once.
        Mock::given(method("GET"))
            .and(path_regex(
                r"^/schedules/bbc_radio_fourfm/\d{4}-\d{2}-\d{2}$",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "programmes": [{
                    "pid": "m000test",
                    "title": "PM",
                    "start_time": prog_start.to_rfc3339(),
                    "end_time": prog_end.to_rfc3339(),
                }]
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        mock_seek_ok_rewound_600(&resolver).await;

        let state = state_with_resolver(resolver.uri());
        let outcome = restart(&state).await.expect("should succeed");
        assert!(
            matches!(outcome, RestartOutcome::BbcLiveOk { .. }),
            "expected BbcLiveOk, got {outcome:?}"
        );

        // Cache must now contain today's entry.
        let cached = state
            .schedule_cache
            .read()
            .await
            .get("bbc_radio_fourfm", today);
        assert!(
            cached.is_some(),
            "schedule cache should contain today's entry after a miss+fetch"
        );
    }

    /// 8.5 test 12 — resolver schedule endpoint returns 500 → ScheduleUnavailable.
    #[tokio::test]
    async fn bbc_live_today_schedule_fetch_fails() {
        let resolver = MockServer::start().await;
        mount_live_state(&resolver, "bbc_radio_fourfm").await;

        Mock::given(method("GET"))
            .and(path_regex(
                r"^/schedules/bbc_radio_fourfm/\d{4}-\d{2}-\d{2}$",
            ))
            .respond_with(ResponseTemplate::new(500).set_body_string("vpn unavailable"))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        let outcome = restart(&state)
            .await
            .expect("schedule fail should return outcome");
        assert_eq!(outcome, RestartOutcome::ScheduleUnavailable);
    }

    /// 8.5 test 13 — today schedule has no match, yesterday has spanning programme.
    #[tokio::test]
    async fn bbc_live_today_has_no_match_yesterday_fallback_finds_programme() {
        let now = chrono::Utc::now();
        let today = now.date_naive();
        let yesterday = today.pred_opt().unwrap_or(today);

        // Programme started 30 min ago (in yesterday's terms) and ends 30 min from now.
        let prog_start = now - chrono::Duration::minutes(30);
        let prog_end = now + chrono::Duration::minutes(30);

        let resolver = MockServer::start().await;
        mount_live_state(&resolver, "bbc_radio_fourfm").await;

        // Today's schedule: empty (no match for now).
        let today_path = format!("/schedules/bbc_radio_fourfm/{}", today.format("%Y-%m-%d"));
        Mock::given(method("GET"))
            .and(path(&today_path))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "programmes": [] })))
            .expect(1)
            .mount(&resolver)
            .await;

        // Yesterday's schedule: contains a programme spanning midnight.
        let yesterday_path = format!(
            "/schedules/bbc_radio_fourfm/{}",
            yesterday.format("%Y-%m-%d")
        );
        Mock::given(method("GET"))
            .and(path(&yesterday_path))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "programmes": [{
                    "pid": "m000midnight",
                    "title": "Late Night Jazz",
                    "start_time": prog_start.to_rfc3339(),
                    "end_time": prog_end.to_rfc3339(),
                }]
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        mock_seek_ok_rewound_600(&resolver).await;

        let state = state_with_resolver(resolver.uri());
        let outcome = restart(&state)
            .await
            .expect("midnight fallback should succeed");
        match outcome {
            RestartOutcome::BbcLiveOk {
                programme_title, ..
            } => {
                assert_eq!(programme_title, "Late Night Jazz");
            }
            other => panic!("expected BbcLiveOk, got {other:?}"),
        }
    }

    /// 8.5 test 14 — both today and yesterday cached, neither has a matching programme.
    #[tokio::test]
    async fn bbc_live_today_and_yesterday_no_match() {
        let now = chrono::Utc::now();
        let today = now.date_naive();
        let yesterday = today.pred_opt().unwrap_or(today);

        let resolver = MockServer::start().await;
        mount_live_state(&resolver, "bbc_radio_fourfm").await;

        let state = state_with_resolver(resolver.uri());

        // Pre-populate both days with programmes that don't cover now.
        let past_start = now - chrono::Duration::hours(3);
        let past_end = now - chrono::Duration::hours(1);
        let no_match_programme = Programme {
            pid: "m000past".to_string(),
            title: "Old Show".to_string(),
            start_time: past_start,
            end_time: past_end,
        };
        let no_match_sched = Schedule {
            programmes: vec![no_match_programme],
        };
        {
            let mut cache = state.schedule_cache.write().await;
            cache.insert(
                "bbc_radio_fourfm".to_string(),
                today,
                no_match_sched.clone(),
            );
            cache.insert("bbc_radio_fourfm".to_string(), yesterday, no_match_sched);
        }

        let outcome = restart(&state)
            .await
            .expect("no match should return outcome");
        assert_eq!(outcome, RestartOutcome::ScheduleUnavailable);
    }

    /// 8.5 test 15 — schedule cached + matching programme + seek returns OutOfBuffer.
    #[tokio::test]
    async fn bbc_live_rewind_out_of_buffer() {
        let resolver = MockServer::start().await;
        mount_live_state(&resolver, "bbc_radio_fourfm").await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": false,
                "error": { "kind": "seek_out_of_buffer", "buffered_s": 2000 }
            })))
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        prepopulate_today_with_current_programme(&state, "bbc_radio_fourfm", "PM").await;

        let outcome = restart(&state).await.expect("out-of-buffer is not Err");
        assert_eq!(outcome, RestartOutcome::RewindOutOfBuffer);
    }

    /// 8.5 test 16 — schedule cached + matching programme + seek 500 → Err(ResolverSeekFailed).
    #[tokio::test]
    async fn bbc_live_seek_err() {
        let resolver = MockServer::start().await;
        mount_live_state(&resolver, "bbc_radio_fourfm").await;
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal"))
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());
        prepopulate_today_with_current_programme(&state, "bbc_radio_fourfm", "PM").await;

        let err = restart(&state).await.expect_err("seek 500 should error");
        assert!(
            matches!(err, PlaybackOpsError::ResolverSeekFailed(_)),
            "expected ResolverSeekFailed, got {err:?}"
        );
    }

    // ── Task 8.6 — Cache-on-second-call test ──────────────────────────────────

    /// Two back-to-back restart calls on the same live station must make exactly
    /// one schedule HTTP call (the second call hits the in-process cache).
    #[tokio::test]
    async fn bbc_live_back_to_back_restart_hits_cache_on_second_call() {
        let now = chrono::Utc::now();
        let prog_start = now - chrono::Duration::minutes(10);
        let prog_end = now + chrono::Duration::minutes(50);

        let resolver = MockServer::start().await;

        // /state called twice (once per restart).
        Mock::given(method("GET"))
            .and(path("/state"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "playing",
                "stationId": "bbc_radio_fourfm",
            })))
            .expect(2)
            .mount(&resolver)
            .await;

        // /schedules — MUST be called exactly once (second call hits cache).
        Mock::given(method("GET"))
            .and(path_regex(
                r"^/schedules/bbc_radio_fourfm/\d{4}-\d{2}-\d{2}$",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "programmes": [{
                    "pid": "m000pm",
                    "title": "PM",
                    "start_time": prog_start.to_rfc3339(),
                    "end_time": prog_end.to_rfc3339(),
                }]
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        // /seek called twice (once per restart).
        Mock::given(method("POST"))
            .and(path("/seek"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "rewound_s": 600,
            })))
            .expect(2)
            .mount(&resolver)
            .await;

        let state = state_with_resolver(resolver.uri());

        let first = restart(&state).await.expect("first restart should succeed");
        assert!(
            matches!(first, RestartOutcome::BbcLiveOk { .. }),
            "first restart should be BbcLiveOk, got {first:?}"
        );

        let second = restart(&state)
            .await
            .expect("second restart should succeed");
        assert!(
            matches!(second, RestartOutcome::BbcLiveOk { .. }),
            "second restart should be BbcLiveOk, got {second:?}"
        );

        // Wiremock `.expect(1)` on the schedule endpoint is verified on drop.
    }
}
