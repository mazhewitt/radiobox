//! MCP-adapter tests for `dispatch_restart_mcp`. Guard the JSON envelope
//! shapes and `AppError::PlaybackFailed.message` prefix strings that
//! downstream MCP clients depend on. Provider-routing logic is covered in
//! `crate::playback_ops::restart::tests` — these tests only assert the
//! adapter's wrapping.
use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::resolve::Programme;
use crate::server::ServerState;

use super::super::errors::AppError;
use super::dispatch_restart_mcp;
use super::tests_common::{bbc_state_with_resolver, degraded_spotify_state, spotify_state};

/// Pre-populate the schedule cache with a programme covering now.
async fn prepopulate_today_with_current_programme(
    state: &Arc<ServerState>,
    station_id: &str,
    programme_title: &str,
) {
    use crate::resolve::Schedule;
    let now = chrono::Utc::now();
    let today = now.date_naive();
    let programme = Programme {
        pid: "m000test".to_string(),
        title: programme_title.to_string(),
        start_time: now - chrono::Duration::minutes(10),
        end_time: now + chrono::Duration::minutes(50),
    };
    let sched = Schedule {
        programmes: vec![programme],
    };
    let mut cache = state.schedule_cache.write().await;
    cache.insert(station_id.to_string(), today, sched);
}

// ── Spotify success ───────────────────────────────────────────────────────

/// Spotify seek ok → `{"action":"restart","provider":"spotify"}`.
// spec: playback/restart-while-current-provider-is-spotify-hits-spotify-web-api-seek
#[tokio::test]
async fn spotify_ok_envelope_shape() {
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
    let value = dispatch_restart_mcp(&state)
        .await
        .expect("Spotify restart should succeed");

    assert_eq!(value["action"], "restart");
    assert_eq!(value["provider"], "spotify");
    assert!(value.get("status").is_none(), "no status on success");
}

// ── BBC on-demand success ─────────────────────────────────────────────────

/// BBC on-demand seek ok → `{"action":"restart","provider":"bbc","kind":"on_demand"}`.
#[tokio::test]
async fn bbc_on_demand_ok_envelope_shape() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "playing",
            "title": "Desert Island Discs",
        })))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true,
            "position_s": 0,
        })))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    let value = dispatch_restart_mcp(&state)
        .await
        .expect("BBC on-demand restart should succeed");

    assert_eq!(value["action"], "restart");
    assert_eq!(value["provider"], "bbc");
    assert_eq!(value["kind"], "on_demand");
    assert!(value.get("status").is_none(), "no status on success");
}

/// On-demand OutOfBuffer (resolver returns `ok:false` for malformed
/// absolute seek) → `OnDemandSeekFailed` outcome → envelope with
/// `"status":"seek_failed"`, `"provider":"bbc"`, `"kind":"on_demand"`.
#[tokio::test]
async fn bbc_on_demand_seek_failed_envelope_shape() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "playing",
            "title": "Desert Island Discs",
        })))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": false,
            "error": { "buffered_s": 1800 }
        })))
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    let value = dispatch_restart_mcp(&state)
        .await
        .expect("on-demand seek_failed is Ok JSON, not AppError");

    assert_eq!(value["action"], "restart");
    assert_eq!(value["status"], "seek_failed");
    assert_eq!(value["provider"], "bbc");
    assert_eq!(value["kind"], "on_demand");
}

// ── BBC live success ──────────────────────────────────────────────────────

/// BBC live seek ok → envelope includes `rewound_s` and `programme_title`.
#[tokio::test]
async fn bbc_live_ok_envelope_shape() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "playing",
            "stationId": "bbc_radio_fourfm",
        })))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true,
            "rewound_s": 600,
        })))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    prepopulate_today_with_current_programme(&state, "bbc_radio_fourfm", "PM").await;

    let value = dispatch_restart_mcp(&state)
        .await
        .expect("BBC live restart should succeed");

    assert_eq!(value["action"], "restart");
    assert_eq!(value["provider"], "bbc");
    assert_eq!(value["kind"], "live");
    assert_eq!(value["rewound_s"], 600u64);
    assert_eq!(value["programme_title"], "PM");
    assert!(value.get("status").is_none(), "no status on success");
}

/// Resolver clamps short of the programme start, reporting mpv's fractional
/// snapshot duration → MCP envelope carries the distance actually rewound
/// (floored to whole seconds), not the requested delta.
// spec: playback/restart-on-bbc-live-when-the-programme-started-before-the-rewind-window
// spec: live-radio/programme-restart-beyond-the-rewind-window
#[tokio::test]
async fn bbc_live_clamped_rewind_envelope_reports_actual_distance() {
    use crate::resolve::contracts::{contract, ContractExt};
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "playing",
            "stationId": "bbc_radio_fourfm",
        })))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(
                contract("seek/rewind-from-live").with_field("rewound_s", json!(300.4)),
            ),
        )
        .expect(1)
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    // Programme started ~10 min ago → requested delta ≈ 600.
    prepopulate_today_with_current_programme(&state, "bbc_radio_fourfm", "PM").await;

    let value = dispatch_restart_mcp(&state).await.expect("ok");
    assert_eq!(value["kind"], "live");
    assert_eq!(value["rewound_s"], 300u64);
    assert_eq!(value["programme_title"], "PM");
    assert!(value.get("status").is_none());
}

// ── Refusal envelopes ─────────────────────────────────────────────────────

/// Idle state → `{"action":"restart","status":"nothing_playing"}`.
#[tokio::test]
async fn bbc_idle_returns_nothing_playing_envelope() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "state": "idle" })))
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    let value = dispatch_restart_mcp(&state)
        .await
        .expect("idle is Ok(nothing_playing)");

    assert_eq!(value["action"], "restart");
    assert_eq!(value["status"], "nothing_playing");
}

/// Resolver unreachable → `{"action":"restart","status":"resolver_unavailable"}`.
#[tokio::test]
async fn resolver_unreachable_returns_resolver_unavailable_envelope() {
    let state = bbc_state_with_resolver("http://127.0.0.1:1".to_string());
    let value = dispatch_restart_mcp(&state)
        .await
        .expect("unreachable resolver is Ok(resolver_unavailable)");

    assert_eq!(value["action"], "restart");
    assert_eq!(value["status"], "resolver_unavailable");
}

/// Schedule fetch 503 → `{"action":"restart","status":"schedule_unavailable","provider":"bbc","kind":"live"}`.
#[tokio::test]
async fn schedule_unavailable_envelope_shape() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "playing",
            "stationId": "bbc_radio_fourfm",
        })))
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path_regex(
            r"^/schedules/bbc_radio_fourfm/\d{4}-\d{2}-\d{2}$",
        ))
        .respond_with(ResponseTemplate::new(503).set_body_string("vpn unavailable"))
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    let value = dispatch_restart_mcp(&state)
        .await
        .expect("schedule fail is Ok(schedule_unavailable)");

    assert_eq!(value["action"], "restart");
    assert_eq!(value["status"], "schedule_unavailable");
    assert_eq!(value["provider"], "bbc");
    assert_eq!(value["kind"], "live");
}

/// Live seek out-of-buffer → `{"action":"restart","status":"rewind_out_of_buffer","provider":"bbc","kind":"live"}`.
#[tokio::test]
async fn rewind_out_of_buffer_envelope_shape() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "playing",
            "stationId": "bbc_radio_fourfm",
        })))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": false,
            "error": { "kind": "seek_out_of_buffer", "buffered_s": 2000 },
        })))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    prepopulate_today_with_current_programme(&state, "bbc_radio_fourfm", "PM").await;

    let value = dispatch_restart_mcp(&state)
        .await
        .expect("out-of-buffer is Ok(rewind_out_of_buffer)");

    assert_eq!(value["action"], "restart");
    assert_eq!(value["status"], "rewind_out_of_buffer");
    assert_eq!(value["provider"], "bbc");
    assert_eq!(value["kind"], "live");
}

// ── Error prefix preservation ─────────────────────────────────────────────

/// Degraded Spotify → `AppError::PlaybackFailed` with `spotify_unauthorised:` prefix.
#[tokio::test]
async fn spotify_degraded_preserves_unauthorised_prefix() {
    let state = degraded_spotify_state();

    let err = dispatch_restart_mcp(&state)
        .await
        .expect_err("degraded Spotify must error");
    match err {
        AppError::PlaybackFailed { tool, message } => {
            assert_eq!(tool.as_deref(), Some("playback_control"));
            assert!(
                message.starts_with("spotify_unauthorised: "),
                "message must preserve prefix, got: {message}"
            );
        }
        other => panic!("expected PlaybackFailed, got {other:?}"),
    }
}

/// Spotify 500 → `AppError::PlaybackFailed` with `spotify_restart_failed:` prefix.
#[tokio::test]
async fn spotify_5xx_preserves_restart_failed_prefix() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;

    Mock::given(method("PUT"))
        .and(path("/v1/me/player/seek"))
        .respond_with(ResponseTemplate::new(500).set_body_string("internal error"))
        .mount(&api)
        .await;

    let state = spotify_state(&dir, &accounts, &api).await;
    let err = dispatch_restart_mcp(&state)
        .await
        .expect_err("Spotify 5xx must error");
    match err {
        AppError::PlaybackFailed { message, .. } => {
            assert!(
                message.starts_with("spotify_restart_failed: "),
                "message must preserve prefix, got: {message}"
            );
        }
        other => panic!("expected PlaybackFailed, got {other:?}"),
    }
}

/// BBC live seek 500 → `AppError::PlaybackFailed` with `resolver_seek_failed:` prefix.
#[tokio::test]
async fn bbc_live_seek_5xx_preserves_resolver_seek_failed_prefix() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "playing",
            "stationId": "bbc_radio_fourfm",
        })))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(500).set_body_string("internal server error"))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    prepopulate_today_with_current_programme(&state, "bbc_radio_fourfm", "PM").await;

    let err = dispatch_restart_mcp(&state)
        .await
        .expect_err("5xx seek must produce PlaybackFailed");
    match err {
        AppError::PlaybackFailed { tool, message } => {
            assert_eq!(tool.as_deref(), Some("playback_control"));
            assert!(
                message.starts_with("resolver_seek_failed: "),
                "message must have resolver_seek_failed: prefix, got: {message}"
            );
        }
        other => panic!("expected PlaybackFailed, got {other:?}"),
    }
}
