//! Spoken "next"/"skip", "previous"/"go back", "quieter"/"turn it down"
//! → `playback_control(action=…)` (speech-understanding scenarios).
//!
//! Each utterance is routed through the PRODUCTION skill router (the one
//! `ServerState::new` builds), so the deterministic regex parser and its
//! claim order ahead of BBC / Spotify are both exercised. The LLM fallback
//! path's prompt mapping + schema enum are checked as supporting evidence.

use radiobox_voice::skill::Utterance;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::tests_common::spotify_ctx;
use crate::skills::{OrchestratorContext, RoutePath};

/// The wire action the playback_control prompt maps `phrase` to.
fn prompt_action_for(phrase: &str) -> String {
    let needle = format!("'{phrase}'");
    let line = super::PLAYBACK_CONTROL_PROMPT_FRAGMENT
        .lines()
        .find(|l| l.contains(&needle) && l.contains("action='"))
        .unwrap_or_else(|| panic!("prompt has no mapping line for {phrase:?}"));
    let rest = line.split("action='").nth(1).unwrap();
    rest.split('\'').next().unwrap().to_string()
}

fn schema_has_action(wire: &str) -> bool {
    super::playback_control_tools()[0]["function"]["parameters"]["properties"]["action"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == wire)
}

/// Route `phrase` through the production router's claim phase and assert
/// the playback-control skill parsed it to `playback_control(action=wire)`.
async fn assert_utterance_emits(ctx: &OrchestratorContext, phrase: &str, wire: &str) {
    let routed = ctx
        .state
        .skill_router
        .route_claimed(ctx, &Utterance::text(phrase))
        .await
        .unwrap_or_else(|| panic!("no skill claimed {phrase:?}"));
    assert_eq!(routed.skill_id, "playback-control", "claimer of {phrase:?}");
    assert!(matches!(routed.route_path, RoutePath::Claimed));
    let outcome = routed
        .result
        .unwrap_or_else(|f| panic!("{phrase:?} dispatch failed: {f:?}"));
    assert_eq!(
        outcome.tool.as_deref(),
        Some("playback_control"),
        "{phrase:?}"
    );
    assert_eq!(outcome.result["action"], wire, "{phrase:?}");
    // Supporting: the LLM fallback path is told the same mapping, and the
    // schema allows the action.
    assert_eq!(
        prompt_action_for(phrase),
        wire,
        "prompt mapping for {phrase:?}"
    );
    assert!(schema_has_action(wire), "schema enum lacks {wire:?}");
}

async fn spotify_skip_ctx(
    dir: &TempDir,
    accounts: &MockServer,
    api: &MockServer,
    endpoint: &str,
    calls: u64,
) -> OrchestratorContext {
    Mock::given(method("POST"))
        .and(path(endpoint))
        .respond_with(ResponseTemplate::new(204))
        .expect(calls)
        .mount(api)
        .await;
    spotify_ctx(dir, accounts, api).await
}

// spec: speech-understanding/next-utterance-produces-playback-control-action-next
#[tokio::test]
async fn next_and_skip_utterances_emit_playback_next_and_hit_next_track_handler() {
    let dir = TempDir::new().unwrap();
    let (accounts, api) = (MockServer::start().await, MockServer::start().await);
    // One runtime next-track call per utterance; `expect(2)` is verified
    // when `api` drops.
    let ctx = spotify_skip_ctx(&dir, &accounts, &api, "/v1/me/player/next", 2).await;
    for phrase in ["next", "skip"] {
        assert_utterance_emits(&ctx, phrase, "next").await;
    }
}

// spec: speech-understanding/previous-utterance-produces-playback-control-action-previous
#[tokio::test]
async fn previous_and_go_back_utterances_emit_playback_previous() {
    let dir = TempDir::new().unwrap();
    let (accounts, api) = (MockServer::start().await, MockServer::start().await);
    let ctx = spotify_skip_ctx(&dir, &accounts, &api, "/v1/me/player/previous", 2).await;
    for phrase in ["previous", "go back"] {
        assert_utterance_emits(&ctx, phrase, "previous").await;
    }
}

// spec: speech-understanding/quieter-utterance-produces-playback-control-action-volume-down
#[tokio::test]
async fn quieter_and_turn_it_down_utterances_emit_volume_down() {
    let dir = TempDir::new().unwrap();
    let (accounts, api) = (MockServer::start().await, MockServer::start().await);
    // dry_run (test default) answers the host-volume call offline.
    let ctx = spotify_ctx(&dir, &accounts, &api).await;
    for phrase in ["quieter", "turn it down"] {
        assert_utterance_emits(&ctx, phrase, "volume_down").await;
    }
}
