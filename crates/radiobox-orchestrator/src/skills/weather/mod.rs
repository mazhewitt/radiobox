//! Weather dispatch — composes a short spoken forecast from open-meteo's
//! structured response (MeteoSwiss ICON-CH model), via Gemma prose.
//!
//! Weather is a Gemma-routed tool (no closed-vocab regex). Gemma picks
//! `weather_query(horizon)` from the supported tool schema; the LLM-
//! fallthrough dispatcher then calls [`dispatch::dispatch_weather`] with the
//! parsed horizon. This module just performs the open-meteo fetch + prose
//! composition + speak.
//!
//! Failures (open-meteo timeout, Gemma error, empty response) fall back
//! to a deterministic English template so the user always hears
//! something. The speech path reuses `dispatch_confirmation` (the same
//! seam ShoppingListSkill uses for variable-length text).
//!
//! Default location lives in [`crate::preferences::Preferences`]
//! (a JSON file at `$RADIOBOX_PREFERENCES_PATH`, Küsnacht by default).

use async_trait::async_trait;
use radiobox_common::skill_prompts::{weather_tools, WEATHER_PROMPT_FRAGMENT};
use radiobox_common::span::{current_turn_id, SpanGuard};
use radiobox_voice::ollama;
use radiobox_voice::skill::{
    Claim, IntentVia, Skill, SkillFailure, SkillFailureKind, SkillManifest, SkillOutcome, Utterance,
};
use radiobox_voice::{tools, Input, ResolvedPlayable, VoiceConfig};
use serde_json::Value;
use uuid::Uuid;

use super::OrchestratorContext;

#[cfg(test)]
mod channel_dispatch_tests;
#[cfg(test)]
mod channel_fixtures;
#[cfg(test)]
mod channel_mocks;
mod clock;
pub(crate) mod dispatch;
mod format;
#[cfg(test)]
mod geocode_bias_tests;
#[cfg(test)]
mod location_override_tests;
mod outcome;
mod payload;
mod prompts;
#[cfg(test)]
mod tests_common;

use dispatch::dispatch_weather;
use prompts::WEATHER_SCOPED_SYSTEM_PROMPT;

/// Weather is LLM-routed only — there is no closed-vocab regex path.
///
/// With the skill-picker flag off, this skill participates in the
/// aggregator through `system_prompt_fragment` + `tool_subset`, and its
/// `try_dispatch` always returns `None` (the aggregator picks the tool
/// and dispatches via the resolved-command demux).
///
/// With the flag on (per the `skill-claim-router-weather-spike` change),
/// this skill is picker-selected: its `claim` returns `None` (no cheap
/// match), and the picker routes weather-shaped utterances here. Its
/// `dispatch` then issues a scoped LLM call with **only** the weather
/// prompt fragment and **only** `tools=[weather_query]`.
pub struct WeatherSkill;

impl WeatherSkill {
    pub fn new() -> Self {
        Self
    }
}

impl Default for WeatherSkill {
    fn default() -> Self {
        Self::new()
    }
}

/// Weather has no cheap regex claim (claims_via_regex=false) — it's
/// picker-routed with an aggregator safety net.
static MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: false,
    picker_advertised: true,
    aggregator_order: Some(6),
    before: &[],
};

#[async_trait]
impl Skill<OrchestratorContext> for WeatherSkill {
    fn id(&self) -> &'static str {
        "weather"
    }

    fn manifest(&self) -> &'static SkillManifest {
        &MANIFEST
    }

    fn description(&self) -> &'static str {
        "weather forecasts and current conditions for the household's location"
    }

    /// Legacy seam: with the picker flag OFF, the aggregator dispatches
    /// weather. This `try_dispatch` keeps returning `None` so weather
    /// stays an aggregator-routed skill on that path.
    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        None
    }

    /// Weather never claims cheaply: there's no closed-vocab regex for
    /// "weather"-like phrasings worth maintaining. With the picker flag
    /// off, this `None` lets the aggregator handle weather as today.
    /// With the flag on, the picker selects weather based on the
    /// utterance shape and the router calls `dispatch` directly.
    async fn claim(&self, _ctx: &OrchestratorContext, _utt: &Utterance) -> Option<Claim> {
        None
    }

    /// Picker-routed path: scoped LLM call with weather-only prompt and
    /// `tools=[weather_query]`. The aggregator still carries weather
    /// (`aggregator_order: Some(6)` in the manifest) as a safety net —
    /// the picker is an overlay, not a replacement, so audio-only and
    /// picker-failure paths still need to reach `weather_query`.
    async fn dispatch(
        &self,
        ctx: &OrchestratorContext,
        utt: &Utterance,
        _claim: Claim,
    ) -> Result<SkillOutcome, SkillFailure> {
        let input = Input::text(utt.text.clone());
        let cfg = VoiceConfig::for_intent();
        let scoped_tools = weather_tools();
        // Scoped skill: `think: false`.
        let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
        let intent_span = SpanGuard::start("orchestrator", "voice.intent", turn_id)
            .attr("scope", "scoped")
            .attr("skill", self.id())
            .attr("model", cfg.model.as_str());
        let chat_result = ollama::chat(
            &input,
            &cfg,
            WEATHER_SCOPED_SYSTEM_PROMPT,
            &scoped_tools,
            false,
        )
        .await;
        intent_span.end(chat_result.is_ok());
        let tool_call = match chat_result {
            Ok(c) => c,
            Err(err) => {
                let kind = classify_voice_error(&err);
                return Err(SkillFailure::new(kind, err.to_string()));
            }
        };
        let command = tools::tool_call_to_command(&tool_call)
            .map_err(|e| SkillFailure::new(SkillFailureKind::Internal, e.to_string()))?;
        let resolved = radiobox_voice::resolve::resolve(command)
            .map_err(|e| SkillFailure::new(SkillFailureKind::Internal, e.to_string()))?;
        match &resolved.playable {
            ResolvedPlayable::WeatherQuery { .. } => {}
            other => {
                return Err(SkillFailure::new(
                    SkillFailureKind::Internal,
                    format!("weather scoped dispatch resolved a non-weather tool: {other:?}"),
                ));
            }
        }
        dispatch_weather(ctx, &resolved, IntentVia::Llm).await
    }

    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some(WEATHER_PROMPT_FRAGMENT)
    }

    fn tool_subset(&self) -> Vec<Value> {
        weather_tools()
    }

    fn help_fragment(&self) -> Option<&'static radiobox_common::help_topics::HelpTopic> {
        Some(&radiobox_common::help_topics::WEATHER)
    }
}

fn classify_voice_error(err: &anyhow::Error) -> SkillFailureKind {
    use radiobox_voice::VoiceError;
    if let Some(voice_error) = err.downcast_ref::<VoiceError>() {
        match voice_error {
            VoiceError::OllamaUnreachable { .. } => SkillFailureKind::OllamaUnreachable,
            _ => SkillFailureKind::Internal,
        }
    } else {
        SkillFailureKind::Internal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Task 3.2: the weather skill's scoped LLM call MUST send only the
    /// `weather_query` tool. Any other tool name showing up here would
    /// indicate the aggregator's union of tool subsets has bled into
    /// the scoped path — exactly the bug the spike is designed to
    /// prevent.
    /// The picker-scoped prompt MUST teach the model both arms of the
    /// location rule: when to set `location` AND when to omit it. The
    /// aggregator's `WEATHER_PROMPT_FRAGMENT` is covered by an analogous
    /// test on the wire surface (http_tool_schemas) — the *scoped*
    /// prompt is private to this module, so the test lives here.
    #[test]
    fn weather_scoped_prompt_teaches_location_omit_rule_with_examples() {
        // The scoped prompt avoids literal `→ weather_query(...)` syntax
        // examples — Gemma mimics them as prose under the narrow
        // single-tool surface (observed 2026-05-24 on gemma4:e4b-nvfp4).
        // Rules are stated in prose; the test pins the two key surfaces:
        // the named-location instruction and the omit instruction with
        // its no-location phrases.
        let p = WEATHER_SCOPED_SYSTEM_PROMPT;
        assert!(
            p.contains("Do NOT set `location`") || p.contains("must omit `location`"),
            "scoped prompt must state the omit rule explicitly; got:\n{p}"
        );
        // Named-location instruction surface.
        assert!(
            p.contains("'in Flims'") || p.contains("'in Lugano'"),
            "scoped prompt must reference at least one named-location example phrase; got:\n{p}"
        );
        // No-location example phrases.
        assert!(
            p.contains("'what's the weather'") && p.contains("'what's the weather here'"),
            "scoped prompt must enumerate the no-location example phrases; got:\n{p}"
        );
    }

    #[test]
    fn weather_scoped_tool_list_is_exactly_weather_query() {
        let tools = weather_tools();
        let names: Vec<String> = tools
            .iter()
            .filter_map(|t| {
                t.get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(|n| n.as_str())
                    .map(|s| s.to_string())
            })
            .collect();
        assert_eq!(names, vec!["weather_query".to_string()]);
        // Belt + braces: assert no other registered tool names appear
        // anywhere in the serialised tool list (defensive against any
        // future tool ending up in `weather_tools()`).
        let serialised = serde_json::to_string(&tools).expect("serialise");
        for forbidden in [
            "play_live_radio",
            "play_audio",
            "search_bbc_sounds",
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
        ] {
            assert!(
                !serialised.contains(forbidden),
                "weather scoped tool list leaked tool name `{forbidden}`"
            );
        }
    }
}
