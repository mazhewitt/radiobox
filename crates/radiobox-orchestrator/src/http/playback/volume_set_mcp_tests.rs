//! MCP-adapter tests for `dispatch_volume_set_mcp`. Guard the JSON envelope
//! shapes for the three key cases: BBC happy, out-of-range, missing level.
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::tests_common::bbc_state_with_resolver;
use super::{execute_playback_control_with_delta, PlaybackControlRequestAction};

/// BBC happy: envelope shape carries action/provider/level/volume_percent/clamped.
/// Body→percent mapping itself is covered by `volume_set_calibrated_table_…`.
#[tokio::test]
async fn bbc_volume_set_happy_envelope_shape() {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/volume/host"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "volume_percent": 60,
            "clamped": false,
        })))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    let value = execute_playback_control_with_delta(
        &state,
        PlaybackControlRequestAction::VolumeSet,
        None,
        Some(5),
    )
    .await
    .expect("BBC volume set should succeed");

    assert_eq!(value["action"], "volume_set");
    assert_eq!(value["provider"], "bbc");
    assert_eq!(value["level"], 5u64);
    assert_eq!(value["volume_percent"], 60u64);
    assert_eq!(value["clamped"], false);
}

/// Boundary: level=0 → POST `{ "absolute_percent": 0 }` (spec scenario "Set volume 0 lands at 0%").
#[tokio::test]
async fn bbc_volume_set_level_zero_posts_absolute_percent_zero() {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/volume/host"))
        .and(wiremock::matchers::body_json(
            json!({ "absolute_percent": 0 }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "volume_percent": 0,
            "clamped": false,
        })))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    let value = execute_playback_control_with_delta(
        &state,
        PlaybackControlRequestAction::VolumeSet,
        None,
        Some(0),
    )
    .await
    .expect("BBC volume set 0 should succeed");

    assert_eq!(value["level"], 0u64);
    assert_eq!(value["volume_percent"], 0u64);
}

/// Boundary: level=10 → POST `{ "absolute_percent": 100 }` (spec scenario "Set volume 10 lands at 100%").
// spec: playback/set-volume-10-lands-at-host-master-100
#[tokio::test]
async fn bbc_volume_set_level_ten_posts_absolute_percent_hundred() {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/volume/host"))
        .and(wiremock::matchers::body_json(
            json!({ "absolute_percent": 100 }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "volume_percent": 100,
            "clamped": false,
        })))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    let value = execute_playback_control_with_delta(
        &state,
        PlaybackControlRequestAction::VolumeSet,
        None,
        Some(10),
    )
    .await
    .expect("BBC volume set 10 should succeed");

    assert_eq!(value["level"], 10u64);
    assert_eq!(value["volume_percent"], 100u64);
}

/// Out-of-range: level=12 → `status: "level_out_of_range"`, no resolver call.
#[tokio::test]
async fn volume_set_out_of_range_returns_status_without_resolver_call() {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/volume/host"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "volume_percent": 100,
            "clamped": false,
        })))
        .expect(0)
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    let value = execute_playback_control_with_delta(
        &state,
        PlaybackControlRequestAction::VolumeSet,
        None,
        Some(12),
    )
    .await
    .expect("out-of-range is Ok (graceful)");

    assert_eq!(value["action"], "volume_set");
    assert_eq!(value["status"], "level_out_of_range");
}

/// Volume-scale calibration: each user-level 0..=10 must POST the
/// calibrated amixer `absolute_percent` per the table below.
///
/// Mapping is hard-coded: level 0 → 0% (true mute); level N ∈ 1..=10
/// → 28 + 8 * (N - 1). Pi's Apple-dongle Headphone control is dB-linear
/// with a dead zone below ~25%; this puts family-comfort at level 5
/// (~60% / -24 dB) and keeps level 1 audibly on (~28% / -44 dB).
#[tokio::test]
async fn volume_set_calibrated_table_maps_levels_to_amixer_percent() {
    let table: [(u8, u8); 11] = [
        (0, 0),
        (1, 28),
        (2, 36),
        (3, 44),
        (4, 52),
        (5, 60),
        (6, 68),
        (7, 76),
        (8, 84),
        (9, 92),
        (10, 100),
    ];

    for (level, expected_percent) in table {
        let resolver = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/volume/host"))
            .and(wiremock::matchers::body_json(
                json!({ "absolute_percent": expected_percent }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "volume_percent": expected_percent,
                "clamped": false,
            })))
            .expect(1)
            .mount(&resolver)
            .await;

        let state = bbc_state_with_resolver(resolver.uri());
        let value = execute_playback_control_with_delta(
            &state,
            PlaybackControlRequestAction::VolumeSet,
            None,
            Some(level),
        )
        .await
        .unwrap_or_else(|e| panic!("volume_set level={level} should succeed, got: {e:?}"));

        assert_eq!(
            value["level"], level as u64,
            "envelope level mismatch for input level={level}"
        );
        assert_eq!(
            value["volume_percent"], expected_percent as u64,
            "envelope volume_percent mismatch for input level={level}"
        );
    }
}

/// Missing level: level=None → `status: "missing_level"`, no resolver call.
#[tokio::test]
async fn volume_set_missing_level_returns_status_without_resolver_call() {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/volume/host"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "volume_percent": 100,
            "clamped": false,
        })))
        .expect(0)
        .mount(&resolver)
        .await;

    let state = bbc_state_with_resolver(resolver.uri());
    let value = execute_playback_control_with_delta(
        &state,
        PlaybackControlRequestAction::VolumeSet,
        None,
        None,
    )
    .await
    .expect("missing level is Ok (graceful)");

    assert_eq!(value["action"], "volume_set");
    assert_eq!(value["status"], "missing_level");
}
