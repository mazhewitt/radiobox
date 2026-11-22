//! Maths skill — picker-routed deterministic dispatch with Gemma fallback.
//!
//! Mirrors WeatherSkill's claim=None / try_dispatch=None shape, but the
//! dispatch loop differs: parser-first, scoped Gemma only when the parser
//! misses, deterministic template prose (no LLM prose hop).

use async_trait::async_trait;
use radiobox_common::skill_prompts::{maths_tools, MATHS_PROMPT_FRAGMENT};
use radiobox_voice::skill::{
    Claim, IntentVia, Skill, SkillFailure, SkillFailureKind, SkillManifest, SkillOutcome, Utterance,
};
use radiobox_voice::types::{ParsedCommand, ResolvedPlayable};
use radiobox_voice::{ResolvedCommand, VoiceError};
use serde_json::{json, Value};
use tracing::warn;

use super::super::scoped_extract::scoped_extract;
use super::super::OrchestratorContext;
use super::{arithmetic, convert, units};
use crate::confirmation::dispatch_confirmation;

/// System prompt for the scoped LLM call (picker-routed path).
///
/// Carries the universal heard_text + wake-phrase contract from SHARED_FOOTER,
/// but NOT the bare-stop / bare-pause cross-skill rules — irrelevant when only
/// calculate and convert are on offer.
///
/// States the percent→/100 rule and the cup=250ml rule explicitly so Gemma's
/// fallback path agrees with the parser.
// Empirical note: this prompt is the **scoped fallback** path — picker-routed
// utterances that the deterministic `parser::parse_maths` failed to match.
// Common shapes (percent/fraction/multiplier-verb/simple-arithmetic) reach
// here only when the parser missed, so the prompt prioritises the *long-tail*
// shapes that need LLM help — chiefly the volume↔mass ingredient-density
// crossings. Added worked examples for those after a UTM probe showed Gemma
// inventing `to_unit="mass"` for "how much does a cup of sugar weigh". The
// "NEVER refuse" line counters Gemma's documented empty-content failure
// mode (see project_gemma_e4b_bare_percent_refusal).
pub(crate) const MATHS_SCOPED_SYSTEM_PROMPT: &str = "\
You are the maths intent parser for a household voice assistant. The user asked for arithmetic or a unit conversion. Emit exactly one tool call to `calculate` or `convert`. NEVER refuse — there is always a valid tool call for any maths or conversion question; do not return prose.

- `calculate` — for arithmetic: sums, differences, products, fractions, percentages, and multiplier verbs (triple/double/halve). Treat 'X percent of Y' as the expression '(X/100)*Y'. Only use +, -, *, /, parentheses, and decimal numbers in the expression.
- `convert` — for unit conversions. Accepted from_unit/to_unit values:
  - mass: g, kg, mg, oz, lb
  - volume: ml, l, cup, tbsp, tsp, fl_oz
  - distance: cm, m, mm, km, in, ft
  - temperature: celsius, fahrenheit
  - stick (mass alias: 1 stick = 113 g)
  - gas_mark
  - slow_oven, moderate_oven, hot_oven, very_hot_oven (as from_unit only)
  - cup is the metric cup (250 ml)
- Supply `ingredient` ONLY when the conversion crosses volume↔mass (cup↔g, tbsp↔g, etc.). Recognised ingredients: flour, sugar, brown sugar, butter, oats, rice, honey, milk, water, cocoa, almonds, salt.

Volume↔mass examples (mimic the tool-call shape exactly):
- '9 cups of flour in grams' → convert(value=9, from_unit='cup', to_unit='g', ingredient='flour', heard_text='9 cups of flour in grams')
- 'how many grams in a cup of butter' → convert(value=1, from_unit='cup', to_unit='g', ingredient='butter', heard_text='how many grams in a cup of butter')
- 'how much does a cup of sugar weigh' → convert(value=1, from_unit='cup', to_unit='g', ingredient='sugar', heard_text='how much does a cup of sugar weigh')

Other rules:
- Always populate `heard_text` with your verbatim transcription.
- If the audio begins with the wake phrase 'hey jarvis' (or variants like 'hi jarvis', 'jarvis'), ignore the wake phrase and act on the command that follows it. The wake phrase is the trigger — never refuse or call a tool because of it.";

pub(crate) const FALLBACK_TEMPLATE_TEXT: &str =
    "I can do arithmetic and conversions, but I didn't catch that one.";

pub struct MathsSkill;

impl MathsSkill {
    pub fn new() -> Self {
        Self
    }
}

impl Default for MathsSkill {
    fn default() -> Self {
        Self::new()
    }
}

/// Maths has no cheap regex claim — picker-routed with an aggregator
/// safety net (parser-first inside dispatch, scoped LLM on parser miss).
static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: false,
    picker_advertised: true,
    aggregator_order: Some(8),
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for MathsSkill {
    fn id(&self) -> &'static str {
        "maths"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    fn description(&self) -> &'static str {
        "quick arithmetic and unit conversions (calculate, convert)"
    }

    /// Legacy seam: try_dispatch=None so the aggregator retains maths tools
    /// as a safety net for picker-invalid-response and ASR-degraded turns.
    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        None
    }

    /// Maths never claims cheaply: no closed-vocab regex claim path.
    /// The picker routes maths-shaped utterances here.
    async fn claim(&self, _ctx: &OrchestratorContext, _utt: &Utterance) -> Option<Claim> {
        None
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(MATHS_PROMPT_FRAGMENT)
    }

    fn tool_subset(&self) -> Vec<Value> {
        maths_tools()
    }

    fn help_fragment(&self) -> Option<&'static radiobox_common::help_topics::HelpTopic> {
        Some(&radiobox_common::help_topics::MATHS)
    }

    /// Picker-routed dispatch: parser first, scoped Gemma fallback second.
    async fn dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
        _claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        // Path A: deterministic parser — no Gemma call when matched.
        if let Some(command) = super::parser::parse_maths(&utt.text) {
            return dispatch_maths_command(ctx, command, IntentVia::Regex).await;
        }

        // Path B: scoped Gemma fallback with maths-only tools.
        //
        // maths' named divergence: a failed extraction is NOT a skill
        // failure. Every failing step speaks the polite template instead
        // (`maths-and-conversions` "Gemma fallback returns empty → polite
        // template"), so the helper's single `Result` maps onto one `Err`
        // arm. The two historical warn messages are kept apart by which
        // step the typed error can only have come from: `OllamaUnreachable`
        // AND `NoToolCall` are constructed solely in `radiobox_voice::ollama`
        // (the chat RPC — a reply with no tool call is the chat step's
        // verdict), `UnknownTool`/`MissingArgument`/`BadArgument` solely in
        // `radiobox_voice::tools`, and `UnresolvedEntity` solely in
        // `radiobox_voice::resolve`.
        match scoped_extract(
            self.id(),
            MATHS_SCOPED_SYSTEM_PROMPT,
            &maths_tools(),
            &utt.text,
        )
        .await
        {
            Ok(resolved) => dispatch_maths_resolved(ctx, &resolved, IntentVia::Llm).await,
            Err(e) => match e.downcast_ref::<VoiceError>() {
                Some(
                    VoiceError::UnknownTool { .. }
                    | VoiceError::MissingArgument { .. }
                    | VoiceError::BadArgument { .. },
                ) => {
                    warn!(err = %e, "maths: tool_call_to_command failed, speaking polite template");
                    fallback_template(ctx, IntentVia::Llm, &utt.text).await
                }
                // The resolve step is new on this path (the hand-rolled
                // block dispatched the unresolved command). It can only
                // fail for a playable entity, i.e. a hallucinated non-maths
                // tool — which the old code ended as an `Internal` failure
                // in `dispatch_maths_command`'s catch-all arm, so it does
                // the same here rather than gaining a template.
                Some(VoiceError::UnresolvedEntity { .. }) => Err(SkillFailure::new(
                    SkillFailureKind::Internal,
                    format!("maths scoped extraction resolved a non-maths entity: {e}"),
                )),
                _ => {
                    warn!(err = %e, "maths: scoped Gemma call failed, speaking polite template");
                    fallback_template(ctx, IntentVia::Llm, &utt.text).await
                }
            },
        }
    }
}

/// Dispatch a parsed `Calculate` or `Convert` command to the appropriate
/// handler. Called from both `MathsSkill::dispatch` (picker path) and
/// `dispatch_maths_resolved` (aggregator demux path).
pub(crate) async fn dispatch_maths_command(
    ctx: &OrchestratorContext,
    command: ParsedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let ParsedCommand {
        playable,
        heard_text,
    } = command;
    match playable {
        ResolvedPlayable::Calculate { expression } => {
            dispatch_calculate(ctx, &expression, &heard_text, via).await
        }
        ResolvedPlayable::Convert {
            value,
            from_unit,
            to_unit,
            ingredient,
        } => {
            dispatch_convert(
                ctx,
                value,
                &from_unit,
                &to_unit,
                ingredient.as_deref(),
                &heard_text,
                via,
            )
            .await
        }
        other => Err(SkillFailure::new(
            SkillFailureKind::Internal,
            format!("dispatch_maths_command called with non-maths command: {other:?}"),
        )),
    }
}

/// Called from `dispatch_resolved` in `llm_fallthrough.rs` for the aggregator
/// path (task 5.8). Takes a `ResolvedCommand` carrying `ResolvedPlayable::Calculate`
/// or `ResolvedPlayable::Convert`.
pub(crate) async fn dispatch_maths_resolved(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    match &resolved.playable {
        ResolvedPlayable::Calculate { expression } => {
            dispatch_calculate(ctx, expression, &resolved.heard_text, via).await
        }
        ResolvedPlayable::Convert {
            value,
            from_unit,
            to_unit,
            ingredient,
        } => {
            dispatch_convert(
                ctx,
                *value,
                from_unit,
                to_unit,
                ingredient.as_deref(),
                &resolved.heard_text,
                via,
            )
            .await
        }
        other => Err(SkillFailure::new(
            SkillFailureKind::Internal,
            format!("dispatch_maths_resolved called with non-maths playable: {other:?}"),
        )),
    }
}

async fn dispatch_calculate(
    ctx: &OrchestratorContext,
    expression: &str,
    heard_text: &str,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    match arithmetic::evaluate_expression(expression) {
        Ok(result) => {
            let prose = calculate_template(heard_text, expression, result);
            let _ = dispatch_confirmation(&ctx.state, &prose).await;
            Ok(maths_outcome(
                via,
                "calculate",
                json!({
                    "command": "calculate",
                    "state": "ok",
                    "expression": expression,
                    "result": result,
                    "spoken": prose,
                }),
                json!({
                    "expression": expression,
                    "heard_text": heard_text,
                }),
            ))
        }
        Err(e) => {
            let prose = "I couldn't work that out.";
            warn!(err = %e, expression, "maths: evaluate_expression failed");
            let _ = dispatch_confirmation(&ctx.state, prose).await;
            Ok(maths_outcome(
                via,
                "calculate",
                json!({
                    "command": "calculate",
                    "state": "evaluation_failed",
                    "expression": expression,
                    "error": e.to_string(),
                    "spoken": prose,
                }),
                json!({
                    "expression": expression,
                    "heard_text": heard_text,
                }),
            ))
        }
    }
}

async fn dispatch_convert(
    ctx: &OrchestratorContext,
    value: f64,
    from_unit: &str,
    to_unit: &str,
    ingredient: Option<&str>,
    heard_text: &str,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    match convert(value, from_unit, to_unit, ingredient) {
        Ok(result) => {
            let prose = convert_template(value, from_unit, result, to_unit, ingredient);
            let _ = dispatch_confirmation(&ctx.state, &prose).await;
            Ok(maths_outcome(
                via,
                "convert",
                json!({
                    "command": "convert",
                    "state": "ok",
                    "value": value,
                    "from_unit": from_unit,
                    "to_unit": to_unit,
                    "ingredient": ingredient,
                    "result": result,
                    "spoken": prose,
                }),
                json!({
                    "value": value,
                    "from_unit": from_unit,
                    "to_unit": to_unit,
                    "ingredient": ingredient,
                    "heard_text": heard_text,
                }),
            ))
        }
        Err(units::ConvertError::UnsupportedIngredient(ing)) => {
            let prose = format!("I don't have a density for {ing}.");
            warn!(ingredient = %ing, "maths: unsupported ingredient");
            let _ = dispatch_confirmation(&ctx.state, &prose).await;
            Ok(maths_outcome(
                via,
                "convert",
                json!({
                    "command": "convert",
                    "state": "unsupported_ingredient",
                    "ingredient": ing,
                    "spoken": prose,
                }),
                json!({
                    "value": value,
                    "from_unit": from_unit,
                    "to_unit": to_unit,
                    "ingredient": ingredient,
                    "heard_text": heard_text,
                }),
            ))
        }
        Err(e) => {
            let prose = format!("I can't convert {from_unit} to {to_unit}.");
            warn!(err = %e, from_unit, to_unit, "maths: convert failed");
            let _ = dispatch_confirmation(&ctx.state, &prose).await;
            Ok(maths_outcome(
                via,
                "convert",
                json!({
                    "command": "convert",
                    "state": "unsupported_unit",
                    "from_unit": from_unit,
                    "to_unit": to_unit,
                    "error": e.to_string(),
                    "spoken": prose,
                }),
                json!({
                    "value": value,
                    "from_unit": from_unit,
                    "to_unit": to_unit,
                    "ingredient": ingredient,
                    "heard_text": heard_text,
                }),
            ))
        }
    }
}

async fn fallback_template(
    ctx: &OrchestratorContext,
    via: IntentVia,
    heard_text: &str,
) -> Result<SkillOutcome, SkillFailure> {
    let prose = FALLBACK_TEMPLATE_TEXT;
    let _ = dispatch_confirmation(&ctx.state, prose).await;
    Ok(SkillOutcome {
        reply_text: None,
        via,
        tool: None,
        result: json!({
            "command": null,
            "state": "fallback_template",
            "spoken": prose,
        }),
        confirmation: None,
        activation_args: json!({ "heard_text": heard_text }),
        attributed_skill: Some("maths"),
        follow_up: None,
    })
}

fn maths_outcome(
    via: IntentVia,
    tool: &str,
    result: serde_json::Value,
    args: serde_json::Value,
) -> SkillOutcome {
    SkillOutcome {
        reply_text: None,
        via,
        tool: Some(tool.to_string()),
        result,
        confirmation: None,
        activation_args: args,
        attributed_skill: Some("maths"),
        follow_up: None,
    }
}

// ---------------------------------------------------------------------------
// 5.5  Spoken-template helpers
// ---------------------------------------------------------------------------

/// Format a result to one decimal place, trimming trailing ".0".
/// 187.5 → "187.5", 200.0 → "200", 16.0 → "16".
pub(crate) fn fmt_result(x: f64) -> String {
    let s = format!("{:.1}", x);
    if s.ends_with(".0") {
        s[..s.len() - 2].to_string()
    } else {
        s
    }
}

/// True when the utterance is the recipe-scaling ratio shape. Detected from
/// the heard_text anchors (`scale`, `servings`, `portions`, `people`, `guests`)
/// that the parser's `match_recipe_scaling` requires. Detecting from heard_text
/// rather than the expression form avoids a false positive on plain division
/// utterances like "twelve divided by four" (which also emit a bare `a/b`
/// expression but must use the default template).
fn is_recipe_scaling(heard_text: &str) -> bool {
    let lc = heard_text.to_lowercase();
    lc.contains("scale ")
        || lc.contains(" servings")
        || lc.contains(" portions")
        || lc.contains(" people")
        || lc.contains(" guests")
}

/// Build the spoken sentence for a calculate result.
///
/// Recipe-scaling ratios produce "multiply everything by 1.5."
/// Everything else produces "<tidy heard_text> is <result>."
pub(crate) fn calculate_template(heard_text: &str, _expression: &str, result: f64) -> String {
    if is_recipe_scaling(heard_text) {
        return format!("multiply everything by {}.", fmt_result(result));
    }
    let tidy = tidy_for_speech(heard_text);
    format!("{tidy} is {}.", fmt_result(result))
}

/// Strip wake phrase and question prefix from a heard_text for speech output.
pub(crate) fn tidy_for_speech(s: &str) -> String {
    let lower = s.trim().to_ascii_lowercase();
    let s = strip_speech_wake_phrase(&lower);
    let s = strip_speech_question_prefix(s);
    // Re-apply original capitalisation on the first word by using the tidied lower form.
    // For speech output, lower case is fine for Piper TTS.
    s.trim().to_string()
}

fn strip_speech_wake_phrase(s: &str) -> &str {
    for prefix in &[
        "hey jarvis, ",
        "hey jarvis ",
        "hi jarvis, ",
        "hi jarvis ",
        "jarvis, ",
        "jarvis ",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return rest;
        }
    }
    s
}

fn strip_speech_question_prefix(s: &str) -> &str {
    for prefix in &["what's ", "whats ", "what is "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return rest;
        }
    }
    s
}

/// Build the spoken sentence for a convert result.
pub(crate) fn convert_template(
    value: f64,
    from_unit: &str,
    result: f64,
    to_unit: &str,
    ingredient: Option<&str>,
) -> String {
    let result_str = fmt_result(result);
    let value_str = fmt_result(value);

    // Ingredient-density crossing: "1 cup of flour is 125 grams."
    if let Some(ing) = ingredient {
        let from_spoken = speech_form(from_unit, value);
        let to_spoken = speech_form(to_unit, result);
        return format!("{value_str} {from_spoken} of {ing} is {result_str} {to_spoken}.");
    }

    // Stick: "1 stick is 113 grams." / "2 sticks is 226 grams."
    if from_unit == "stick" {
        let stick_s = if value == 1.0 { "stick" } else { "sticks" };
        let to_spoken = speech_form(to_unit, result);
        return format!("{value_str} {stick_s} is {result_str} {to_spoken}.");
    }

    // Semantic oven: "a moderate oven is about 180 degrees Celsius."
    if matches!(
        from_unit,
        "slow_oven" | "moderate_oven" | "hot_oven" | "very_hot_oven"
    ) {
        let oven_name = match from_unit {
            "slow_oven" => "slow",
            "moderate_oven" => "moderate",
            "hot_oven" => "hot",
            "very_hot_oven" => "very hot",
            _ => from_unit,
        };
        let to_spoken = speech_form(to_unit, result);
        return format!("a {oven_name} oven is about {result_str} {to_spoken}.");
    }

    // Temp → gas mark: "350 Fahrenheit is about gas mark 7."
    if to_unit == "gas_mark" {
        let from_spoken = speech_form_temperature_caps(from_unit);
        return format!("{value_str} {from_spoken} is about gas mark {result_str}.");
    }

    // Gas mark → temp: "gas mark 4 is 180 degrees Celsius."
    if from_unit == "gas_mark" {
        let to_spoken = speech_form(to_unit, result);
        return format!("gas mark {value_str} is {result_str} {to_spoken}.");
    }

    // Default: "500 millilitres is 2 cups."
    let from_spoken = speech_form(from_unit, value);
    let to_spoken = speech_form(to_unit, result);
    format!("{value_str} {from_spoken} is {result_str} {to_spoken}.")
}

/// Return the capitalised temperature name (for `<value> Fahrenheit is about gas mark N.`)
fn speech_form_temperature_caps(unit: &str) -> &'static str {
    match unit {
        "celsius" => "Celsius",
        "fahrenheit" => "Fahrenheit",
        _ => "degrees",
    }
}

/// Return the plural-aware spoken form for a canonical unit and count.
/// Uses the long form ("grams" not "g") for all abbreviated units.
/// Singular only when count == 1.0 exactly.
pub(crate) fn speech_form(canonical: &str, count: f64) -> &'static str {
    let plural = count != 1.0;
    match canonical {
        // Mass
        "g" | "mg" => {
            if plural {
                "grams"
            } else {
                "gram"
            }
        }
        "kg" => {
            if plural {
                "kilograms"
            } else {
                "kilogram"
            }
        }
        "oz" => {
            if plural {
                "ounces"
            } else {
                "ounce"
            }
        }
        "lb" => {
            if plural {
                "pounds"
            } else {
                "pound"
            }
        }
        // Volume
        "ml" => {
            if plural {
                "millilitres"
            } else {
                "millilitre"
            }
        }
        "l" => {
            if plural {
                "litres"
            } else {
                "litre"
            }
        }
        "cup" | "cups" => {
            if plural {
                "cups"
            } else {
                "cup"
            }
        }
        "tbsp" => {
            if plural {
                "tablespoons"
            } else {
                "tablespoon"
            }
        }
        "tsp" => {
            if plural {
                "teaspoons"
            } else {
                "teaspoon"
            }
        }
        "fl_oz" => {
            if plural {
                "fluid ounces"
            } else {
                "fluid ounce"
            }
        }
        // Distance
        "cm" => {
            if plural {
                "centimetres"
            } else {
                "centimetre"
            }
        }
        "m" => {
            if plural {
                "metres"
            } else {
                "metre"
            }
        }
        "mm" => {
            if plural {
                "millimetres"
            } else {
                "millimetre"
            }
        }
        "km" => {
            if plural {
                "kilometres"
            } else {
                "kilometre"
            }
        }
        "in" => {
            if plural {
                "inches"
            } else {
                "inch"
            }
        }
        "ft" => {
            if plural {
                "feet"
            } else {
                "foot"
            }
        }
        // Temperature
        "celsius" => "degrees Celsius",
        "fahrenheit" => "degrees Fahrenheit",
        // Gas mark (used in default branch but also defensively here)
        "gas_mark" => "gas mark",
        // Fallback: not a unit we have a spoken form for
        _ => "units",
    }
}

// ---------------------------------------------------------------------------
// 5.9  Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use radiobox_common::skill_prompts::maths_tools;

    #[test]
    fn id_and_description_are_stable() {
        let skill = MathsSkill::new();
        assert_eq!(skill.id(), "maths");
        assert_eq!(
            skill.description(),
            "quick arithmetic and unit conversions (calculate, convert)"
        );
    }

    #[test]
    fn system_prompt_fragment_is_maths_fragment() {
        let skill = MathsSkill::new();
        assert_eq!(skill.system_prompt_fragment(), Some(MATHS_PROMPT_FRAGMENT));
    }

    #[test]
    fn tool_subset_contains_calculate_and_convert() {
        let skill = MathsSkill::new();
        let tools = skill.tool_subset();
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| {
                t.get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(|n| n.as_str())
            })
            .collect();
        assert!(names.contains(&"calculate"), "missing 'calculate'");
        assert!(names.contains(&"convert"), "missing 'convert'");
    }

    #[test]
    fn scoped_tool_list_is_exactly_calculate_and_convert() {
        let tools = maths_tools();
        let names: Vec<String> = tools
            .iter()
            .filter_map(|t| {
                t.get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(|n| n.as_str())
                    .map(|s| s.to_string())
            })
            .collect();
        assert_eq!(names, vec!["calculate".to_string(), "convert".to_string()]);
        // Belt-and-braces: assert no other tool names appear in the serialised list.
        let serialised = serde_json::to_string(&tools).expect("serialise");
        for forbidden in [
            "play_live_radio",
            "play_audio",
            "playback_control",
            "now_playing",
            "add_to_shopping_list",
            "start_timer",
            "cancel_timer",
            "pause_timer",
            "resume_timer",
            "extend_timer",
            "query_timer",
            "stop_everything",
            "weather_query",
            "play_spotify",
        ] {
            assert!(
                !serialised.contains(forbidden),
                "maths scoped tool list leaked tool name `{forbidden}`"
            );
        }
    }

    #[test]
    fn fallback_template_text_is_polite_refusal() {
        assert_eq!(
            FALLBACK_TEMPLATE_TEXT,
            "I can do arithmetic and conversions, but I didn't catch that one."
        );
    }

    /// Characterisation of maths' named divergence: on the scoped LLM
    /// path a FAILED extraction does not surface a `SkillFailure` at all —
    /// the skill speaks the polite template instead
    /// (`maths-and-conversions` "Gemma fallback returns empty → polite
    /// template"; the activations spec's "maths-routed turn falls through
    /// to the polite-fallback template" scenario reads the same envelope).
    /// An unreachable intent model is the cheapest way to drive a failed
    /// extraction without a fixture server. Pins the behaviour across the
    /// migration onto the shared `scoped_extract` helper, whose single
    /// `Result` covers chat + command + resolve.
    #[tokio::test]
    async fn scoped_llm_path_speaks_the_polite_template_when_extraction_fails() {
        // Port 1 is reserved and refuses instantly.
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");
        // Deliberately NOT removed afterwards: sibling tests in this binary
        // set the same value and run concurrently.
        let cfg = crate::resolve::testutil::test_config("http://127.0.0.1:9".to_string());
        let ctx = OrchestratorContext::new(crate::server::ServerState::new(cfg).expect("state"));
        // A maths utterance the deterministic parser cannot match, so
        // dispatch takes path B.
        let utt =
            Utterance::text("what is two thousand four hundred and seventeen divided by three");
        assert!(
            super::super::parser::parse_maths(&utt.text).is_none(),
            "fixture must miss the parser or the test never reaches the LLM path"
        );

        let outcome = MathsSkill::new()
            .dispatch(&ctx, &utt, Claim::empty())
            .await
            .expect("a failed scoped extraction speaks the template, it does not fail the skill");

        assert_eq!(outcome.via, IntentVia::Llm, "outcome: {outcome:?}");
        assert_eq!(outcome.result["state"], "fallback_template");
        assert_eq!(outcome.result["spoken"], FALLBACK_TEMPLATE_TEXT);
        assert_eq!(outcome.result["command"], Value::Null);
        assert_eq!(outcome.attributed_skill, Some("maths"));
        assert_eq!(outcome.activation_args["heard_text"], utt.text);
    }

    // --- fmt_result ---

    #[test]
    fn fmt_result_trims_trailing_zero() {
        assert_eq!(fmt_result(200.0), "200");
        assert_eq!(fmt_result(16.0), "16");
    }

    #[test]
    fn fmt_result_keeps_decimal() {
        assert_eq!(fmt_result(187.5), "187.5");
        assert_eq!(fmt_result(7.1), "7.1");
    }

    // --- calculate_template ---

    #[test]
    fn calculate_template_percent() {
        let t = calculate_template("twenty percent of eighty", "(20/100)*80", 16.0);
        assert_eq!(t, "twenty percent of eighty is 16.");
    }

    #[test]
    fn calculate_template_strips_whats_prefix() {
        let t = calculate_template("what's twenty percent of eighty", "(20/100)*80", 16.0);
        assert_eq!(t, "twenty percent of eighty is 16.");
    }

    #[test]
    fn calculate_template_ratio_uses_scaling_template() {
        let t = calculate_template("scale this recipe from 4 to 6 servings", "6/4", 1.5);
        assert_eq!(t, "multiply everything by 1.5.");
    }

    #[test]
    fn calculate_template_simple_arithmetic() {
        let t = calculate_template("3 plus 4", "3 + 4", 7.0);
        assert_eq!(t, "3 plus 4 is 7.");
    }

    #[test]
    fn calculate_template_division_is_not_ratio() {
        // "twelve divided by four" emits expression "12 / 4" — same shape as
        // recipe-scaling "6/4" — but the heard_text has no scale/servings/etc.
        // anchor, so the default template must apply, not the scaling template.
        let t = calculate_template("twelve divided by four", "12 / 4", 3.0);
        assert_eq!(t, "twelve divided by four is 3.");
    }

    #[test]
    fn calculate_template_ratio_with_portions_anchor() {
        let t = calculate_template("scale down from 8 to 3 portions", "3/8", 0.375);
        assert_eq!(t, "multiply everything by 0.4.");
    }

    // --- convert_template ---

    #[test]
    fn convert_template_cup_of_flour_to_grams() {
        let t = convert_template(1.0, "cup", 125.0, "g", Some("flour"));
        assert_eq!(t, "1 cup of flour is 125 grams.");
    }

    #[test]
    fn convert_template_stick_singular() {
        let t = convert_template(1.0, "stick", 113.0, "g", None);
        assert_eq!(t, "1 stick is 113 grams.");
    }

    #[test]
    fn convert_template_stick_plural() {
        let t = convert_template(2.0, "stick", 226.0, "g", None);
        assert_eq!(t, "2 sticks is 226 grams.");
    }

    // spec: maths-and-conversions/moderate-oven-converts-to-celsius
    #[test]
    fn convert_template_moderate_oven_to_celsius() {
        let t = convert_template(1.0, "moderate_oven", 180.0, "celsius", None);
        assert_eq!(t, "a moderate oven is about 180 degrees Celsius.");
    }

    #[test]
    fn convert_template_hot_oven_to_fahrenheit() {
        let t = convert_template(1.0, "hot_oven", 428.0, "fahrenheit", None);
        assert_eq!(t, "a hot oven is about 428 degrees Fahrenheit.");
    }

    // spec: maths-and-conversions/425-f-converts-to-gas-mark
    #[test]
    fn convert_template_temp_to_gas_mark() {
        let t = convert_template(425.0, "fahrenheit", 7.0, "gas_mark", None);
        assert_eq!(t, "425 Fahrenheit is about gas mark 7.");
    }

    // spec: maths-and-conversions/convert-350-fahrenheit-to-celsius-affine
    // spec: maths-and-conversions/gas-mark-4-converts-to-celsius
    #[test]
    fn convert_template_gas_mark_to_celsius() {
        let t = convert_template(4.0, "gas_mark", 180.0, "celsius", None);
        assert_eq!(t, "gas mark 4 is 180 degrees Celsius.");
    }

    #[test]
    fn convert_template_default_volume_to_volume() {
        let t = convert_template(500.0, "ml", 2.0, "cup", None);
        assert_eq!(t, "500 millilitres is 2 cups.");
    }

    #[test]
    fn convert_template_mass_to_mass_singular() {
        let t = convert_template(1.0, "oz", 28.3, "g", None);
        assert_eq!(t, "1 ounce is 28.3 grams.");
    }

    #[test]
    fn convert_template_ingredient_plural_cup() {
        let t = convert_template(2.0, "cup", 400.0, "g", Some("sugar"));
        assert_eq!(t, "2 cups of sugar is 400 grams.");
    }

    // --- pluralise / speech_form ---

    #[test]
    fn speech_form_singular_and_plural() {
        assert_eq!(speech_form("g", 1.0), "gram");
        assert_eq!(speech_form("g", 2.0), "grams");
        assert_eq!(speech_form("cup", 1.0), "cup");
        assert_eq!(speech_form("cup", 2.0), "cups");
        assert_eq!(speech_form("celsius", 1.0), "degrees Celsius");
        assert_eq!(speech_form("fahrenheit", 1.0), "degrees Fahrenheit");
        assert_eq!(speech_form("ml", 1.0), "millilitre");
        assert_eq!(speech_form("ml", 500.0), "millilitres");
        assert_eq!(speech_form("oz", 1.0), "ounce");
        assert_eq!(speech_form("oz", 7.1), "ounces");
        assert_eq!(speech_form("in", 1.0), "inch");
        assert_eq!(speech_form("in", 2.0), "inches");
        assert_eq!(speech_form("ft", 1.0), "foot");
        assert_eq!(speech_form("ft", 3.0), "feet");
    }
}
