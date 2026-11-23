//! Regex-claim path for the canonical zone name with "off": the skill's
//! `claim` fires on "balcony lights off" and the claimed turn resolves to
//! the balcony zone with state `off` (no LLM on this path).

use std::sync::Arc;

use radiobox_voice::skill::{Skill, Utterance};

use super::tests_common::{fixture_zone, lights_ctx, runtime_with};
use super::zone::LightCommand;
use super::ControlLightsSkill;

// spec: skill-routing/canonical-off-phrasing-claims
#[tokio::test]
async fn canonical_balcony_off_phrasing_claims_balcony_off() {
    let (kitchen, kitchen_log) = fixture_zone("kitchen");
    let (balcony, balcony_log) = fixture_zone("balcony");
    let runtime = Arc::new(runtime_with(vec![
        (vec!["kitchen"], kitchen),
        (vec!["balcony", "outside"], balcony),
    ]));
    let skill = ControlLightsSkill::new(runtime.clone());
    let ctx = lights_ctx(runtime_with(vec![(vec!["kitchen"], fixture_zone("kitchen").0)]));
    let utt = Utterance::text("balcony lights off");

    let claim = skill
        .claim(&ctx, &utt)
        .await
        .expect("canonical 'balcony lights off' must be claimed");
    assert_eq!(claim.diagnostic.as_deref(), Some("lights-regex"));

    let outcome = skill
        .dispatch(&ctx, &utt, claim)
        .await
        .expect("claimed turn dispatches");
    assert_eq!(outcome.result["zone"], "balcony");
    assert_eq!(outcome.result["state"], "off");

    let logged = balcony_log.lock().unwrap();
    assert_eq!(logged.len(), 1, "exactly one command to the balcony zone");
    assert!(
        matches!(logged[0], LightCommand::Off),
        "balcony receives Off, got {:?}",
        logged[0]
    );
    assert!(kitchen_log.lock().unwrap().is_empty(), "kitchen untouched");
}
