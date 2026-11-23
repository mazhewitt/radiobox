//! skill-routing: the playback-control regex claim for "Jarvis, stop."
//! arriving without the wake-phrase strip, and "skip forward 1 minute"
//! (SeekRelative +60). The end-to-end `/listen` half of the "Jarvis, stop."
//! scenario lives in `tests/skill_routing_playback_claims_listen.rs`.

use radiobox_voice::skill::{IntentVia, Skill, Utterance};
use radiobox_voice::{PlaybackAction, ResolvedPlayable};
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::tests_common::bbc_ctx_with_resolver;
use super::PlaybackControlSkill;
use crate::resolve::{contract, ContractExt};
use crate::skills::shared::normalise_utterance;

// spec: skill-routing/jarvis-stop-regex-claims-to-playbackcontrolskill-stop-via-say
#[tokio::test]
async fn jarvis_comma_stop_normalises_to_stop_and_try_dispatch_resolves_stop() {
    let utt = Utterance::text("Jarvis, stop.");

    assert_eq!(normalise_utterance("Jarvis, stop."), "stop");
    let resolved = PlaybackControlSkill::match_regex(&utt).expect("'Jarvis, stop.' must match");
    assert!(
        matches!(resolved.playable, ResolvedPlayable::Playback(PlaybackAction::Stop)),
        "expected Playback(Stop), got {:?}",
        resolved.playable
    );

    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/playing-live")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/paused")))
        .mount(&resolver)
        .await;
    let ctx = bbc_ctx_with_resolver(resolver.uri());

    let outcome = PlaybackControlSkill::new()
        .try_dispatch(&ctx, &utt)
        .await
        .expect("playback-control must claim 'Jarvis, stop.'")
        .expect("stop dispatch succeeds");
    assert_eq!(outcome.via, IntentVia::Regex);
    assert_eq!(outcome.tool.as_deref(), Some("playback_control"));
    assert_eq!(outcome.result["action"], json!("stop"), "{}", outcome.result);
}

// spec: skill-routing/skip-forward-1-minute-claims-to-playbackcontrolskill-with-seekrelative-60
#[tokio::test]
async fn skip_forward_1_minute_try_dispatch_seeks_relative_plus_60() {
    let utt = Utterance::text("skip forward 1 minute");

    let resolved =
        PlaybackControlSkill::match_regex(&utt).expect("'skip forward 1 minute' must match");
    assert!(
        matches!(
            resolved.playable,
            ResolvedPlayable::Playback(PlaybackAction::SeekRelative { delta_s: 60 })
        ),
        "expected SeekRelative {{ delta_s: 60 }}, got {:?}",
        resolved.playable
    );

    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("state/playing-on-demand").with_field("mediaTime", json!(600)),
        ))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("unpause/playing")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .and(body_partial_json(json!({ "delta_s": 60 })))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("seek/on-demand").with_field("position_s", json!(660)),
        ))
        .expect(1)
        .mount(&resolver)
        .await;
    let ctx = bbc_ctx_with_resolver(resolver.uri());

    let outcome = PlaybackControlSkill::new()
        .try_dispatch(&ctx, &utt)
        .await
        .expect("playback-control must claim 'skip forward 1 minute'")
        .expect("seek dispatch succeeds");
    assert_eq!(outcome.via, IntentVia::Regex);
    assert_eq!(outcome.result["action"], json!("seek_relative"), "{}", outcome.result);
    resolver.verify().await;
}
