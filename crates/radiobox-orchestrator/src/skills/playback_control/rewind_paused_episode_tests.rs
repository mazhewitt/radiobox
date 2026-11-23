//! `playback` scenario "Rewinding a paused episode by voice resumes it".
//!
//! The playback_control prompt maps "rewind 5 minutes" to
//! `seek_relative` with `delta_s = -300`; from there the voice dispatch must
//! send that -300 to the resolver's `/seek` and then `/unpause`, so the
//! episode plays from the new position. Driven through `dispatch_playback`
//! against a wiremock resolver whose bodies come from `contracts/resolver`.

use radiobox_voice::skill::IntentVia;
use radiobox_voice::{PlaybackAction, ResolvedCommand, ResolvedPlayable};
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::dispatch_playback;
use super::tests_common::bbc_ctx_with_resolver;
use crate::conversation::PlaybackIntent;
use crate::resolve::contract;

// spec: playback/rewinding-a-paused-episode-by-voice-resumes-it
#[tokio::test]
async fn rewind_five_minutes_on_a_paused_episode_seeks_back_300s_then_unpauses() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/paused")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .and(body_partial_json(json!({ "delta_s": -300 })))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("seek/on-demand")))
        .expect(1)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("unpause/playing")))
        .expect(1)
        .mount(&resolver)
        .await;
    let ctx = bbc_ctx_with_resolver(resolver.uri());
    // The user paused the episode before the voice command.
    ctx.state.conversation.note_user_stopped().await;

    let rewind = ResolvedCommand {
        playable: ResolvedPlayable::Playback(PlaybackAction::SeekRelative { delta_s: -300 }),
        heard_text: "rewind 5 minutes".to_string(),
    };
    let out = dispatch_playback(&ctx, &rewind, IntentVia::Llm)
        .await
        .expect("rewind succeeds");
    assert_eq!(out.result["status"], "seeked");

    let seen: Vec<String> = resolver
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .map(|r| format!("{} {}", r.method, r.url.path()))
        .collect();
    let seek_at = seen
        .iter()
        .position(|r| r == "POST /seek")
        .unwrap_or_else(|| panic!("no POST /seek: {seen:?}"));
    let unpause_at = seen
        .iter()
        .position(|r| r == "POST /unpause")
        .unwrap_or_else(|| panic!("no POST /unpause: {seen:?}"));
    assert!(unpause_at > seek_at, "the /unpause follows the seek: {seen:?}");
    assert_eq!(
        ctx.state.conversation.intent().await,
        PlaybackIntent::Playing
    );
    resolver.verify().await;
}
