//! Unit tests for per-provider BBC memory recording (provider-named-resume
//! task 2.5). Exercises the shared `record_last_bbc` recorder and the
//! boot-empty invariant. The Spotify recorder is exercised by
//! `skills::spotify` play tests; the boot-None invariant covers both.
use crate::resolve::PlaybackEnvelope;
use crate::server::{BbcContentKind, ServerState};
use radiobox_common::types::ContentType;

use super::record_last_bbc;
use super::tests_common::test_config;

fn envelope(
    title: Option<&str>,
    programme_id: Option<&str>,
    episode_pid: Option<&str>,
) -> PlaybackEnvelope {
    PlaybackEnvelope {
        state: "playing".to_string(),
        title: title.map(ToString::to_string),
        tier: None,
        source: None,
        position_s: None,
        duration_s: None,
        started_at: None,
        programme_id: programme_id.map(ToString::to_string),
        episode_pid: episode_pid.map(ToString::to_string),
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
async fn live_play_records_station_with_no_episode_identity() {
    let state = ServerState::new(test_config()).expect("state");
    record_last_bbc(
        &state,
        &ContentType::LiveRadio,
        "bbc_radio_fourfm",
        &envelope(Some("BBC Radio 4"), Some("b006qykl"), Some("m0011111")),
    )
    .await;
    let last = state.last_bbc.read().await.clone().expect("recorded");
    assert_eq!(last.kind, BbcContentKind::Live);
    assert_eq!(last.station_or_title, "bbc_radio_fourfm");
    assert_eq!(last.programme_id, None, "live memory has no programme id");
    assert_eq!(last.episode_pid, None, "live memory has no episode pid");
    assert_eq!(
        last.programme_title, None,
        "live memory has no on-demand programme label"
    );
}

#[tokio::test]
async fn tier3_episode_identity_is_not_recorded_for_by_pid_replay() {
    // A Tier 3 brand may report an episode pid (best-effort), but play-by-pid
    // only exists on the Tier 1 feed path; recording it would send the cold
    // resume down `/play/chosen { episode_pid, source: tier1 }` for a
    // programme with no feed.
    let state = ServerState::new(test_config()).expect("state");
    let mut env = envelope(Some("In Our Time"), Some("b006qykl"), Some("m0016abc"));
    env.source = Some("tier3".to_string());
    record_last_bbc(&state, &ContentType::Audio, "in our time", &env).await;
    let last = state.last_bbc.read().await.clone().expect("recorded");
    assert_eq!(last.kind, BbcContentKind::OnDemand);
    assert_eq!(last.station_or_title, "In Our Time");
    assert_eq!(last.programme_id, None);
    assert_eq!(last.episode_pid, None);
}

#[tokio::test]
async fn on_demand_play_records_title_and_episode_identity() {
    let state = ServerState::new(test_config()).expect("state");
    record_last_bbc(&state, &ContentType::Audio, "the food programme", &{
        let mut env = envelope(
            Some("The Food Programme"),
            Some("b006qnmr"),
            Some("m0016abc"),
        );
        env.source = Some("tier1".to_string());
        env
    })
    .await;
    let last = state.last_bbc.read().await.clone().expect("recorded");
    assert_eq!(last.kind, BbcContentKind::OnDemand);
    assert_eq!(last.station_or_title, "The Food Programme");
    assert_eq!(last.programme_id.as_deref(), Some("b006qnmr"));
    assert_eq!(last.episode_pid.as_deref(), Some("m0016abc"));
    assert_eq!(
        last.programme_title.as_deref(),
        Some("the food programme"),
        "the PROGRAMME label played under, kept apart from the episode title"
    );
}

/// `station_or_title` is the resolver envelope's title, whose shape is
/// TIMING-DEPENDENT: the resolver seeds the playing state with the ContentRef
/// title (on Tier 1 the composed `"<programme> — <episode>"`) and mpv's
/// `media-title` event then replaces it with the bare episode title, so the
/// play reply carries whichever won the race. Neither shape is the programme,
/// which stepping speaks and re-sends — so the two are recorded separately.
///
/// Here the reply beat the event: the COMPOUND title.
#[tokio::test]
async fn on_demand_records_the_programme_label_beside_a_compound_envelope_title() {
    let state = ServerState::new(test_config()).expect("state");
    record_last_bbc(&state, &ContentType::Audio, "More or Less", &{
        let mut env = envelope(
            Some("More or Less \u{2014} Do Germans really take 19.5 days of sick leave?"),
            Some("b006qshd"),
            Some("m0016abc"),
        );
        env.source = Some("tier1".to_string());
        env
    })
    .await;
    let last = state.last_bbc.read().await.clone().expect("recorded");
    assert_eq!(
        last.station_or_title,
        "More or Less \u{2014} Do Germans really take 19.5 days of sick leave?"
    );
    assert_eq!(last.programme_title.as_deref(), Some("More or Less"));
    assert_eq!(
        last.programme_label(),
        "More or Less",
        "either shape resolves to the programme"
    );
}

/// The other shape: the `media-title` event landed first, so the envelope
/// carries the BARE episode title.
#[tokio::test]
async fn on_demand_records_the_programme_label_beside_a_bare_episode_title() {
    let state = ServerState::new(test_config()).expect("state");
    record_last_bbc(&state, &ContentType::Audio, "More or Less", &{
        let mut env = envelope(
            Some("Do Germans really take 19.5 days of sick leave?"),
            Some("b006qshd"),
            Some("m0016abc"),
        );
        env.source = Some("tier1".to_string());
        env
    })
    .await;
    let last = state.last_bbc.read().await.clone().expect("recorded");
    assert_eq!(
        last.station_or_title,
        "Do Germans really take 19.5 days of sick leave?"
    );
    assert_eq!(last.programme_title.as_deref(), Some("More or Less"));
    assert_eq!(last.programme_label(), "More or Less");
}

/// Tier 3 (and any envelope the resolver could not attribute): the memory
/// still records the title so a cold resume falls back to a title re-resolve.
#[tokio::test]
async fn on_demand_without_episode_identity_records_title_only() {
    let state = ServerState::new(test_config()).expect("state");
    record_last_bbc(
        &state,
        &ContentType::Audio,
        "more or less",
        &envelope(Some("More or Less"), None, None),
    )
    .await;
    let last = state.last_bbc.read().await.clone().expect("recorded");
    assert_eq!(last.kind, BbcContentKind::OnDemand);
    assert_eq!(last.station_or_title, "More or Less");
    assert_eq!(last.programme_id, None);
    assert_eq!(last.episode_pid, None);
}
