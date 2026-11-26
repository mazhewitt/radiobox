//! Voice-path `volume_set`: the word form "volume seven" dispatches exactly
//! like the digit form "volume 7".

use radiobox_voice::skill::{Skill, SkillOutcome, Utterance};
use serde_json::json;
use wiremock::matchers::{body_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::tests_common::bbc_ctx_with_resolver;
use super::PlaybackControlSkill;
use radiobox_voice::{PlaybackAction, ResolvedPlayable};

/// Claim + dispatch `phrase` through the playback skill against a resolver
/// that expects exactly one `{ absolute_percent: 70 }` host-volume POST.
async fn dispatch_volume_seven_phrase(phrase: &str) -> SkillOutcome {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/volume/host"))
        .and(body_json(json!({ "absolute_percent": 70 })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "volume_percent": 70,
            "clamped": false,
        })))
        .expect(1)
        .mount(&resolver)
        .await;

    let ctx = bbc_ctx_with_resolver(resolver.uri());
    PlaybackControlSkill::new()
        .try_dispatch(&ctx, &Utterance::text(phrase))
        .await
        .unwrap_or_else(|| panic!("regex must claim {phrase:?}"))
        .unwrap_or_else(|f| panic!("{phrase:?} dispatch failed: {f:?}"))
}

// spec: playback/voice-utterance-volume-seven-word-form-routes-identically-to-volume-7
#[tokio::test]
async fn volume_seven_word_form_dispatches_same_envelope_as_volume_7() {
    let parsed = PlaybackControlSkill::match_regex(&Utterance::text("volume seven"))
        .expect("regex must claim 'volume seven'");
    assert!(matches!(
        parsed.playable,
        ResolvedPlayable::Playback(PlaybackAction::VolumeSet(7))
    ));

    let word = dispatch_volume_seven_phrase("volume seven").await;
    let digit = dispatch_volume_seven_phrase("volume 7").await;

    assert_eq!(digit.result["action"], "volume_set");
    assert_eq!(digit.result["level"], 7u64);
    assert_eq!(word.result, digit.result, "envelope must be identical");
    assert_eq!(word.tool, digit.tool);
    assert_eq!(word.activation_args, digit.activation_args);
    assert_eq!(word.attributed_skill, digit.attributed_skill);
    assert_eq!(word.via, digit.via);
    assert!(word.confirmation.is_none() && digit.confirmation.is_none());
}

/// A volume command heard with a stray leading "play" is claimed as the same
/// command without it; content requests that merely start "play volume …"
/// are not claimed and fall through to normal routing.
#[test]
fn stray_leading_play_volume_shape_claims_only_whole_volume_commands() {
    let claims = [
        ("play volume 7", PlaybackAction::VolumeSet(7)),
        ("play volume seven", PlaybackAction::VolumeSet(7)),
        ("Play volume seven.", PlaybackAction::VolumeSet(7)),
        ("play set volume 7", PlaybackAction::VolumeSet(7)),
        ("play volume up", PlaybackAction::VolumeUp),
        ("play volume down", PlaybackAction::VolumeDown),
    ];
    for (heard, want) in claims {
        let got = PlaybackControlSkill::match_regex(&Utterance::text(heard))
            .unwrap_or_else(|| panic!("{heard:?} must be claimed"));
        assert_eq!(
            got.playable,
            ResolvedPlayable::Playback(want),
            "{heard:?} must dispatch as {want:?}"
        );
    }
    for heard in [
        "play volume 4 by black sabbath",
        "play volume one of the proms",
    ] {
        assert!(
            PlaybackControlSkill::match_regex(&Utterance::text(heard)).is_none(),
            "{heard:?} must fall through to normal routing"
        );
    }
}
