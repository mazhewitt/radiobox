//! Unit tests for per-provider BBC memory recording (provider-named-resume
//! task 2.5). Exercises the shared `record_last_bbc` / `refresh_last_bbc_position`
//! recorders and the boot-empty invariant. The Spotify recorder is exercised
//! by `skills::spotify` play tests; the boot-None invariant covers both.
use crate::resolve::PlaybackEnvelope;
use crate::server::{BbcContentKind, ServerState};
use radiobox_common::types::ContentType;

use super::tests_common::test_config;
use super::{record_last_bbc, refresh_last_bbc_position};

fn envelope(title: Option<&str>, position_s: Option<f64>) -> PlaybackEnvelope {
    PlaybackEnvelope {
        state: "playing".to_string(),
        title: title.map(ToString::to_string),
        tier: None,
        source: None,
        position_s,
        duration_s: None,
        started_at: None,
        error: None,
    }
}

#[tokio::test]
async fn boot_leaves_both_memories_empty() {
    let state = ServerState::new(test_config()).expect("state");
    assert!(state.last_bbc.read().await.is_none());
    assert!(state.last_spotify.read().await.is_none());
}

#[tokio::test]
async fn live_play_records_station_with_no_cursor() {
    let state = ServerState::new(test_config()).expect("state");
    record_last_bbc(
        &state,
        &ContentType::LiveRadio,
        "bbc_radio_fourfm",
        &envelope(Some("BBC Radio 4"), Some(120.0)),
    )
    .await;
    let last = state.last_bbc.read().await.clone().expect("recorded");
    assert_eq!(last.kind, BbcContentKind::Live);
    assert_eq!(last.station_or_title, "bbc_radio_fourfm");
    assert_eq!(last.position_s, None, "live memory has no cursor");
}

#[tokio::test]
async fn on_demand_play_records_title_and_zero_cursor() {
    let state = ServerState::new(test_config()).expect("state");
    record_last_bbc(
        &state,
        &ContentType::Audio,
        "the food programme",
        &envelope(Some("The Food Programme"), None),
    )
    .await;
    let last = state.last_bbc.read().await.clone().expect("recorded");
    assert_eq!(last.kind, BbcContentKind::OnDemand);
    assert_eq!(last.station_or_title, "The Food Programme");
    assert_eq!(last.position_s, Some(0.0));
}

#[tokio::test]
async fn pause_refreshes_on_demand_cursor_only() {
    let state = ServerState::new(test_config()).expect("state");
    // On-demand: cursor advances to the paused position.
    record_last_bbc(
        &state,
        &ContentType::Audio,
        "more or less",
        &envelope(Some("More or Less"), Some(0.0)),
    )
    .await;
    refresh_last_bbc_position(&state, Some(312.5)).await;
    assert_eq!(
        state.last_bbc.read().await.as_ref().unwrap().position_s,
        Some(312.5)
    );

    // Live: refresh is a no-op (stays None — cold replay rejoins live).
    record_last_bbc(
        &state,
        &ContentType::LiveRadio,
        "bbc_radio_fourfm",
        &envelope(Some("BBC Radio 4"), None),
    )
    .await;
    refresh_last_bbc_position(&state, Some(99.0)).await;
    assert_eq!(
        state.last_bbc.read().await.as_ref().unwrap().position_s,
        None
    );
}
