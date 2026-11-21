//! Aggregator-path dispatch regressions for [`super::dispatch`] — zone
//! snapping, colour precedence and the strict off-roster / off-vocabulary
//! refusals. Kept in a sibling file so `dispatch.rs` stays comfortably
//! under the decomposition line bound.

use radiobox_voice::skill::{IntentVia, SkillFailureKind};

use super::dispatch::dispatch_lights_resolved;
use super::tests_common::{fixture_zone, lights_ctx, runtime_with, zone_set_cmd};
use super::zone::{ColorTarget, LightCommand, LightState};

/// Task 3.1 regression: the aggregator path dispatches a snapped
/// canonical zone (`living room`, as the LLM would emit after mapping
/// "sitting room") with a normalised in-vocabulary colour (`yellow`,
/// the LLM's mapping of "banana"). No new dispatch logic — the existing
/// `find_by_canonical` + `colour::resolve` produce the command.
#[tokio::test]
async fn dispatch_resolved_snapped_zone_and_normalised_colour() {
    let (living, log) = fixture_zone("living room");
    let runtime = runtime_with(vec![
        (vec!["kitchen"], fixture_zone("kitchen").0),
        (vec!["living room", "sitting room"], living),
    ]);
    let ctx = lights_ctx(runtime);

    let outcome = dispatch_lights_resolved(
        &ctx,
        &zone_set_cmd("living room", true, Some("yellow")),
        IntentVia::Llm,
    )
    .await
    .expect("snapped zone + normalised colour dispatches");

    assert_eq!(outcome.result["zone"], "living room");
    assert_eq!(outcome.result["state"], "yellow");
    assert_eq!(outcome.result["success"], true);

    let logged = log.lock().unwrap();
    assert_eq!(logged.len(), 1, "exactly one command issued to the zone");
    match &logged[0] {
        LightCommand::Set(LightState {
            color: Some(ColorTarget::Xy { .. }),
            brightness: Some(50),
            dynamic: false,
        }) => {}
        other => panic!("expected yellow Xy at 50%, got {other:?}"),
    }
}

/// Spec "a colour command implies the zone turns on": even when the
/// resolved command carries `on=false`, a present `description` takes the
/// colour branch and issues a `Set` (which turns the zone on) — the
/// `off` signal does not suppress the colour. Guards the mutual-exclusion
/// note in the schema (`state` XOR `description`) at the dispatch layer.
// spec: light-control/colour-description-is-claimed-and-implies-on
#[tokio::test]
async fn dispatch_resolved_colour_wins_over_off_and_turns_on() {
    let (balcony, log) = fixture_zone("balcony");
    let runtime = runtime_with(vec![(vec!["balcony"], balcony)]);
    let ctx = lights_ctx(runtime);

    let outcome = dispatch_lights_resolved(
        &ctx,
        &zone_set_cmd("balcony", false, Some("yellow")),
        IntentVia::Llm,
    )
    .await
    .expect("colour description dispatches even with on=false");

    assert_eq!(
        outcome.result["state"], "yellow",
        "reports the colour, not 'off'"
    );
    assert_eq!(outcome.result["success"], true);
    let logged = log.lock().unwrap();
    assert_eq!(logged.len(), 1);
    assert!(
        matches!(logged[0], LightCommand::Set(_)),
        "issues a Set (turns on), not Off: {:?}",
        logged[0]
    );
}

/// Spec scenario "LLM-emitted zone is still validated strictly": a zone
/// that is not configured surfaces UnknownEntity and issues no command.
// spec: light-control/llm-emitted-zone-is-still-validated-strictly
#[tokio::test]
async fn dispatch_resolved_off_roster_zone_is_rejected() {
    let (kitchen, log) = fixture_zone("kitchen");
    let runtime = runtime_with(vec![(vec!["kitchen"], kitchen)]);
    let ctx = lights_ctx(runtime);

    let err = dispatch_lights_resolved(&ctx, &zone_set_cmd("garage", true, None), IntentVia::Llm)
        .await
        .expect_err("an unconfigured zone must be rejected");
    assert_eq!(err.kind, SkillFailureKind::UnknownEntity);
    assert!(log.lock().unwrap().is_empty(), "no command issued");
}

/// An off-vocabulary colour the LLM failed to normalise still degrades
/// to a clean UnknownEntity rather than a wrong action.
// spec: light-control/un-normalised-colour-word-degrades-to-a-safe-spoken-refusal
#[tokio::test]
async fn dispatch_resolved_off_vocab_colour_is_rejected() {
    let (balcony, log) = fixture_zone("balcony");
    let runtime = runtime_with(vec![(vec!["balcony"], balcony)]);
    let ctx = lights_ctx(runtime);

    let err = dispatch_lights_resolved(
        &ctx,
        &zone_set_cmd("balcony", true, Some("banana")),
        IntentVia::Llm,
    )
    .await
    .expect_err("an unresolvable colour must be rejected");
    assert_eq!(err.kind, SkillFailureKind::UnknownEntity);
    assert!(log.lock().unwrap().is_empty(), "no command issued");
}
