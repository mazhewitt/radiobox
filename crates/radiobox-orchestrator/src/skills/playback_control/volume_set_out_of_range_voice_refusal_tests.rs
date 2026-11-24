//! Voice-path `volume_set` above 10: direct dispatch of
//! `PlaybackAction::VolumeSet(15)` is refused with the full spoken phrase
//! and the MCP-shaped `level_out_of_range` result, without calling the
//! resolver.

use serde_json::json;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::dispatch_playback;
use super::tests_common::{bbc_ctx_with_resolver, volume_set_resolved};
use radiobox_voice::skill::IntentVia;

// spec: playback/out-of-range-level-via-voice-surfaces-the-spoken-refusal
#[tokio::test]
async fn voice_volume_set_fifteen_speaks_full_refusal_without_resolver_call() {
    // Any request at all to the resolver fails the test on drop.
    let resolver = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&resolver)
        .await;

    let ctx = bbc_ctx_with_resolver(resolver.uri());
    let outcome = dispatch_playback(&ctx, &volume_set_resolved(15), IntentVia::Regex)
        .await
        .expect("out-of-range level must be a graceful refusal, not a failure");

    let confirmation = outcome
        .confirmation
        .expect("voice refusal must carry a spoken confirmation");
    assert_eq!(confirmation.text, "volume goes from zero to ten");
    assert_eq!(
        outcome.result,
        json!({ "action": "volume_set", "status": "level_out_of_range" }),
        "result must match the MCP refusal shape"
    );
    assert!(
        resolver.received_requests().await.unwrap_or_default().is_empty(),
        "out-of-range volume_set must not call the resolver"
    );
}
