//! Unit tests for per-provider BBC memory recording (provider-named-resume
//! task 2.5). Exercises the shared `record_last_bbc` recorder and the
//! boot-empty invariant. The Spotify recorder is exercised by
//! `skills::spotify` play tests; the boot-None invariant covers both.
//!
//! Every envelope here is DESERIALISED from a resolver contract fixture
//! (`contracts/resolver/**`, see `crate::resolve::contracts`) rather than
//! hand-built, so a change to the resolver's play reply lands as a red test
//! here instead of a silently stale struct literal.
use crate::resolve::contracts::{contract, ContractExt};
use crate::resolve::PlaybackEnvelope;
use crate::server::{BbcContentKind, ServerState};
use radiobox_common::types::ContentType;
use serde_json::{json, Value};

use super::record_last_bbc;
use super::tests_common::test_config;

/// The programme / episode identity the `play-chosen` fixtures carry.
const PROGRAMME: &str = "b006qshd";
const EPISODE_PID: &str = "m000zz04";

fn envelope(body: Value) -> PlaybackEnvelope {
    serde_json::from_value(body).expect("a contract body is a PlaybackEnvelope")
}

// spec: provider-named-resume/no-prior-play-leaves-memory-empty
#[tokio::test]
async fn boot_leaves_both_memories_empty() {
    let state = ServerState::new(test_config()).expect("state");
    assert!(state.playback.last_bbc().await.is_none());
    assert!(state.playback.last_spotify().await.is_none());
}

// spec: provider-named-resume/successful-bbc-play-records-last-bbc
#[tokio::test]
async fn live_play_records_station_with_no_episode_identity() {
    let state = ServerState::new(test_config()).expect("state");
    // The live reply carries no identity of its own; it is added here so the
    // assertions below pin the LIVE PATH dropping it, rather than passing
    // because there was nothing to drop.
    record_last_bbc(
        &state,
        &ContentType::LiveRadio,
        "bbc_radio_fourfm",
        &envelope(
            contract("play/live-radio")
                .adding_field("programme_id", json!(PROGRAMME))
                .adding_field("episode_pid", json!(EPISODE_PID)),
        ),
    )
    .await;
    let last = state.playback.last_bbc().await.expect("recorded");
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
    // programme with no feed. The Tier 3 fixture carries no pid, so one is
    // added — the point of the test is that it is DROPPED.
    let state = ServerState::new(test_config()).expect("state");
    let env =
        envelope(contract("play-chosen/tier3").adding_field("episode_pid", json!(EPISODE_PID)));
    record_last_bbc(&state, &ContentType::Audio, "in our time", &env).await;
    let last = state.playback.last_bbc().await.expect("recorded");
    assert_eq!(last.kind, BbcContentKind::OnDemand);
    assert_eq!(last.station_or_title, "The Infinite Monkey Cage");
    assert_eq!(last.programme_id, None);
    assert_eq!(last.episode_pid, None);
}

// spec: provider-named-resume/successful-bbc-play-records-last-bbc
#[tokio::test]
async fn on_demand_play_records_title_and_episode_identity() {
    let state = ServerState::new(test_config()).expect("state");
    record_last_bbc(
        &state,
        &ContentType::Audio,
        "more or less",
        &envelope(contract("play-chosen/tier1-by-pid")),
    )
    .await;
    let last = state.playback.last_bbc().await.expect("recorded");
    assert_eq!(last.kind, BbcContentKind::OnDemand);
    assert_eq!(
        last.station_or_title, "More or Less \u{2014} Radio 4 episode 4",
        "the envelope title verbatim (the fixture is the composed race outcome)"
    );
    assert_eq!(last.programme_id.as_deref(), Some(PROGRAMME));
    assert_eq!(last.episode_pid.as_deref(), Some(EPISODE_PID));
    assert_eq!(
        last.programme_title.as_deref(),
        Some("more or less"),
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
/// Here the reply beat the event: the COMPOUND title, which is what the
/// `play-chosen/tier1-by-pid` fixture carries; the media-title fixture is the
/// other race outcome.
#[tokio::test]
async fn on_demand_records_the_programme_label_beside_a_compound_envelope_title() {
    let state = ServerState::new(test_config()).expect("state");
    record_last_bbc(
        &state,
        &ContentType::Audio,
        "More or Less",
        &envelope(contract("play-chosen/tier1-by-pid")),
    )
    .await;
    let last = state.playback.last_bbc().await.expect("recorded");
    assert_eq!(
        last.station_or_title, "More or Less \u{2014} Radio 4 episode 4",
        "the fixture's title is the composed shape (reply beat the media-title event)"
    );
    assert_eq!(last.programme_title.as_deref(), Some("More or Less"));
    assert_eq!(
        last.programme_label(),
        "More or Less",
        "either shape resolves to the programme"
    );
}

/// The other shape: the `media-title` event landed first, so the envelope
/// carries the BARE episode title — which is exactly what the resolver's
/// `tier1-by-pid-media-title` case records.
#[tokio::test]
async fn on_demand_records_the_programme_label_beside_a_bare_episode_title() {
    let state = ServerState::new(test_config()).expect("state");
    record_last_bbc(
        &state,
        &ContentType::Audio,
        "More or Less",
        &envelope(contract("play-chosen/tier1-by-pid-media-title")),
    )
    .await;
    let last = state.playback.last_bbc().await.expect("recorded");
    assert_eq!(last.station_or_title, "Radio 4 episode 4");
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
        &envelope(
            contract("play-chosen/tier1-by-pid")
                .without_field("episode_pid")
                .without_field("programme_id"),
        ),
    )
    .await;
    let last = state.playback.last_bbc().await.expect("recorded");
    assert_eq!(last.kind, BbcContentKind::OnDemand);
    assert_eq!(
        last.station_or_title, "More or Less \u{2014} Radio 4 episode 4",
        "the envelope title verbatim (the fixture is the composed race outcome)"
    );
    assert_eq!(last.programme_id, None);
    assert_eq!(last.episode_pid, None);
}
