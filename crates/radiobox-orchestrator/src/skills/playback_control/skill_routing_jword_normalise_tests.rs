//! skill-routing: the leading wake-word j-word strip in `normalise_utterance`
//! on the non-wakeword (`/say`, corpus-replay) path, and the anchoring that
//! keeps a mid-utterance j-word intact.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use radiobox_voice::skill::{
    Claim, IntentVia, Skill, SkillFailure, SkillManifest, SkillOutcome, Utterance,
};
use radiobox_voice::{PlaybackAction, ResolvedPlayable};
use serde_json::json;
use wiremock::MockServer;

use super::{normalise_utterance, PlaybackControlSkill};
use crate::config::Config;
use crate::server::ServerState;
use crate::skills::{OrchestratorContext, RoutePath, SkillRouter};

fn regex_action(text: &str) -> Option<PlaybackAction> {
    let resolved = PlaybackControlSkill::match_regex(&Utterance::text(text))?;
    match resolved.playable {
        ResolvedPlayable::Playback(a) => Some(a),
        other => panic!("expected Playback, got {other:?}"),
    }
}

// ── "Jarvis stop" (no comma) ─────────────────────────────────────────

// spec: skill-routing/jarvis-stop-no-comma-also-regex-claims
#[test]
fn jarvis_stop_without_comma_normalises_to_stop_and_regex_claims_stop() {
    assert_eq!(normalise_utterance("Jarvis stop"), "stop");
    assert_eq!(regex_action("Jarvis stop"), Some(PlaybackAction::Stop));
}

// ── Whisper j-word mishearings ───────────────────────────────────────

// spec: skill-routing/whisper-j-word-mishearing-also-strips
#[test]
fn whisper_jword_mishearings_strip_and_resolve_to_their_playback_action() {
    for (heard, normalised, action) in [
        ("java pause", "pause", PlaybackAction::Pause),
        ("jevis louder", "louder", PlaybackAction::VolumeUp),
        ("jericho next", "next", PlaybackAction::Next),
    ] {
        assert_eq!(normalise_utterance(heard), normalised, "{heard:?}");
        assert_eq!(regex_action(heard), Some(action), "{heard:?}");
    }
}

// ── Mid-utterance j-word ─────────────────────────────────────────────

/// Aggregator stand-in that records the utterance text it was handed.
struct Capturing {
    seen: Arc<Mutex<Vec<String>>>,
}

static CAPTURING_MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: false,
    picker_advertised: false,
    aggregator_order: Some(0),
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for Capturing {
    fn id(&self) -> &'static str {
        "llm-fallthrough"
    }
    fn manifest(&self) -> &'static SkillManifest {
        &CAPTURING_MANIFEST
    }
    async fn try_dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        Some(self.dispatch(ctx, utt, Claim::empty()).await)
    }
    async fn dispatch(
        &self,
        _ctx: &OrchestratorContext,
        utt: &Utterance,
        _claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        self.seen.lock().unwrap().push(utt.text.clone());
        Ok(SkillOutcome {
            reply_text: None,
            via: IntentVia::Llm,
            tool: None,
            result: json!({}),
            confirmation: None,
            activation_args: json!({}),
            attributed_skill: None,
            follow_up: None,
        })
    }
}

// spec: skill-routing/mid-utterance-j-word-is-not-stripped
#[tokio::test]
async fn mid_utterance_jword_is_kept_unmatched_and_falls_through_intact() {
    assert_eq!(normalise_utterance("play java tutorial"), "play java tutorial");
    assert_eq!(normalise_utterance("Play Java Tutorial"), "play java tutorial");
    assert_eq!(regex_action("play java tutorial"), None);

    // Resolver with no mocks: the catalog probe 404s and misses.
    let resolver = MockServer::start().await;
    let dir = tempfile::TempDir::new().expect("tempdir");
    let cfg = Config {
        resolver_url: resolver.uri(),
        timer_state_path: dir.path().join("timers.json"),
        activations_dir: dir.path().join("activations"),
        preferences_path: dir.path().join("prefs.json"),
        ..Config::test_default()
    };
    let ctx = OrchestratorContext::new(ServerState::new(cfg).expect("state"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let router = SkillRouter::new(
        vec![Box::new(PlaybackControlSkill::new())],
        Box::new(Capturing { seen: seen.clone() }),
    );

    let result = router
        .route(&ctx, Utterance::text("play java tutorial"))
        .await;
    assert_eq!(result.route_path, RoutePath::AggregatorFallthrough);
    assert_eq!(result.skill_id, "llm-fallthrough");
    assert_eq!(*seen.lock().unwrap(), vec!["play java tutorial".to_string()]);
}
