//! Dispatch for the waste-collection skill: the aggregator demux entry
//! point, the via attribution the router depends on, and the outcome
//! envelopes handed back to the skill runner.

use chrono::{Datelike, Local, NaiveDate};
use radiobox_voice::skill::{Claim, IntentVia, SkillFailure, SkillFailureKind, SkillOutcome};
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
use serde_json::{json, Value};

use super::format::render_for_intent;
use super::intent::{intent_from_tool_stream, WasteIntent};
use crate::confirmation::dispatch_confirmation;
use crate::skills::OrchestratorContext;
use crate::waste_schedule::Stream;

/// Aggregator demux entry point (called from `llm_fallthrough::
/// dispatch_resolved` when the LLM emits `waste_collection_query`).
pub(crate) async fn dispatch_waste_resolved(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let stream_str = match &resolved.playable {
        ResolvedPlayable::WasteCollectionQuery { stream } => stream.as_str(),
        other => {
            return Err(SkillFailure::new(
                SkillFailureKind::Internal,
                format!("dispatch_waste_resolved received non-waste playable: {other:?}"),
            ));
        }
    };
    match intent_from_tool_stream(stream_str) {
        Some(intent) => dispatch_intent(ctx, intent, via).await,
        None => render_unknown_stream(ctx, via).await,
    }
}

/// The router calls `dispatch` either after the claim layer returned
/// `Some(Claim::empty())` (regex path) OR after the picker selected
/// this skill without a prior claim. The regex `claim()` always stamps
/// `diagnostic = "waste-collection"`; absence of that stamp means the
/// picker routed us here, so attribute via=Llm in activations.
pub(super) fn via_from_claim(claim: &Claim) -> IntentVia {
    if claim.diagnostic.as_deref() == Some("waste-collection") {
        IntentVia::Regex
    } else {
        IntentVia::Llm
    }
}

pub(super) async fn dispatch_intent(
    ctx: &OrchestratorContext,
    intent: WasteIntent,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let registry = ctx.state.waste_loader_registry.as_ref();
    let today = registry.fixed_today().unwrap_or_else(today_local);
    let prose = render_for_intent(intent, today, registry);
    let activation = activation_args(intent);
    let _ = dispatch_confirmation(&ctx.state, &prose).await;
    Ok(SkillOutcome {
        reply_text: None,
        via,
        tool: Some("waste_collection_query".to_string()),
        result: json!({
            "command": "waste_collection_query",
            "stream": intent.stream().map(Stream::id).unwrap_or("any"),
            "spoken": prose,
            "today": today.to_string(),
        }),
        confirmation: None,
        activation_args: activation,
        attributed_skill: Some("waste-collection"),
        follow_up: None,
    })
}

fn activation_args(intent: WasteIntent) -> Value {
    json!({
        "stream": intent.stream().map(Stream::id).unwrap_or("any"),
        "intent": intent.diagnostic_id(),
    })
}

pub(super) async fn render_unknown_stream(
    ctx: &OrchestratorContext,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let prose = "I didn't catch which collection you meant. \
                 You can ask about cardboard, paper, refuse, green waste, Christmas tree, or leaves."
        .to_string();
    let _ = dispatch_confirmation(&ctx.state, &prose).await;
    Ok(SkillOutcome {
        reply_text: None,
        via,
        tool: Some("waste_collection_query".to_string()),
        result: json!({
            "command": "waste_collection_query",
            "state": "unknown_stream",
            "spoken": prose,
        }),
        confirmation: None,
        activation_args: json!({"intent": "unknown_stream"}),
        attributed_skill: Some("waste-collection"),
        follow_up: None,
    })
}

fn today_local() -> NaiveDate {
    let now = Local::now();
    NaiveDate::from_ymd_opt(now.year(), now.month(), now.day()).expect("valid local date")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn via_attribution_distinguishes_regex_from_picker() {
        // The regex `claim()` impl stamps `diagnostic = "waste-collection"`.
        // dispatch() reads that stamp to attribute the activation row
        // correctly. Without the stamp the router picked this skill
        // (e.g. via the picker), so via=Llm.
        let regex_claim = Claim::empty().with_diagnostic("waste-collection");
        assert_eq!(via_from_claim(&regex_claim), IntentVia::Regex);
        let picker_claim = Claim::empty();
        assert_eq!(via_from_claim(&picker_claim), IntentVia::Llm);
        // A different diagnostic (defensive — shouldn't happen in
        // practice) is treated as picker-routed.
        let other = Claim::empty().with_diagnostic("something-else");
        assert_eq!(via_from_claim(&other), IntentVia::Llm);
    }
}
