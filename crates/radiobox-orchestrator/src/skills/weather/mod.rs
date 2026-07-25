//! Weather dispatch — composes a short spoken forecast from open-meteo's
//! structured response (MeteoSwiss ICON-CH model), via Gemma prose.
//!
//! Weather is a Gemma-routed tool (no closed-vocab regex). Gemma picks
//! `weather_query(horizon)` from the supported tool schema; the LLM-
//! fallthrough dispatcher then calls [`dispatch_weather`] with the parsed
//! horizon. This module just performs the open-meteo fetch + prose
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

#[cfg(test)]
mod location_override_tests {
    //! Task group 7: per-query location override integration tests.
    use radiobox_voice::skill::IntentVia;
    use serde_json::json;

    use super::channel_fixtures::{
        build_state_with_geocoder, weather_command_with_location, weather_today_command,
    };
    use super::channel_mocks::{
        canned_today_body, geocode_empty_body, geocode_flims_body, spawn_geocoder,
        spawn_open_meteo, spawn_open_meteo_capturing, spawn_satellite_202,
    };
    use super::dispatch::dispatch_weather;
    use crate::skills::{Channel, OrchestratorContext};

    /// 7.2: Voice channel + location override fires interstitial, calls
    /// geocoder once with name=Flims&count=5, then calls open-meteo with
    /// the geocoded lat/lon. Outcome is state=ok with location=Flims.
    #[tokio::test]
    async fn voice_channel_location_fires_interstitial_geocoder_and_openmeteo_to_flims_coords() {
        let (sat_url, sat_calls) = spawn_satellite_202().await;
        let (geocoder_url, geocoder_queries) = spawn_geocoder(geocode_flims_body()).await;
        let (om_url, om_queries) = spawn_open_meteo_capturing(canned_today_body()).await;
        let state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
        let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
        let cmd = weather_command_with_location("Flims");

        let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
            .await
            .expect("dispatch_weather must succeed for known location");

        // Satellite: exactly one call — the weather_fetching interstitial.
        let recorded = sat_calls.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec!["weather_fetching".to_string()],
            "Voice+location turn must fire exactly weather_fetching interstitial; got {recorded:?}"
        );

        // Geocoder: exactly one call, query contains name=Flims and count=5.
        let geo_qs = geocoder_queries.lock().unwrap().clone();
        assert_eq!(
            geo_qs.len(),
            1,
            "geocoder must be called exactly once; got {geo_qs:?}"
        );
        let geo_q = &geo_qs[0];
        assert!(
            geo_q.contains("name=Flims"),
            "geocoder query must include name=Flims; got: {geo_q}"
        );
        assert!(
            geo_q.contains("count=5"),
            "geocoder query must include count=5; got: {geo_q}"
        );

        // Open-meteo: exactly one call, with Flims lat/lon.
        let om_qs = om_queries.lock().unwrap().clone();
        assert_eq!(
            om_qs.len(),
            1,
            "open-meteo must be called exactly once; got {om_qs:?}"
        );
        let om_q = &om_qs[0];
        assert!(
            om_q.contains("latitude=46.83705"),
            "open-meteo query must include Flims latitude; got: {om_q}"
        );
        assert!(
            om_q.contains("longitude=9.28458"),
            "open-meteo query must include Flims longitude; got: {om_q}"
        );

        // Outcome envelope.
        assert_eq!(outcome.result["state"], "ok");
        assert_eq!(outcome.result["location"], "Flims");
        assert_eq!(outcome.activation_args["location"], "Flims");
    }

    /// 7.3: Unknown location triggers geocode-failed outcome. Open-meteo
    /// is never called. Satellite gets exactly weather_fetching (tts is
    /// disabled so dispatch_confirmation is a no-op).
    #[tokio::test]
    async fn voice_channel_unknown_location_speaks_not_found_template_and_skips_openmeteo() {
        let (sat_url, sat_calls) = spawn_satellite_202().await;
        let (geocoder_url, geocoder_queries) = spawn_geocoder(geocode_empty_body()).await;
        let (om_url, om_count) = spawn_open_meteo(canned_today_body()).await;
        let state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
        let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
        let cmd = weather_command_with_location("Tweedlebumph");

        let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
            .await
            .expect("dispatch_weather must return Ok on geocode failure");

        // Satellite: exactly weather_fetching (interstitial fired in
        // resolve_location_override; dispatch_confirmation is a no-op
        // because tts_enabled=false in test_config).
        let recorded = sat_calls.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec!["weather_fetching".to_string()],
            "on geocode failure satellite must only see weather_fetching; got {recorded:?}"
        );

        // Geocoder: one call.
        assert_eq!(
            geocoder_queries.lock().unwrap().len(),
            1,
            "geocoder must be called exactly once"
        );

        // Open-meteo: zero calls.
        assert_eq!(
            *om_count.lock().unwrap(),
            0,
            "open-meteo must NOT be called when geocoding fails"
        );

        // Outcome envelope.
        assert_eq!(outcome.result["state"], "geocode_failed");
        assert_eq!(outcome.result["location_requested"], "Tweedlebumph");
        assert_eq!(outcome.result["spoken"], "I couldn't find Tweedlebumph.");
        assert_eq!(outcome.activation_args["location"], "Tweedlebumph");
    }

    /// 7.4: Regression — no location on command → geocoder is never called.
    #[tokio::test]
    async fn voice_channel_no_location_does_not_call_geocoder() {
        let (sat_url, sat_calls) = spawn_satellite_202().await;
        let (geocoder_url, geocoder_queries) = spawn_geocoder(geocode_flims_body()).await;
        let (om_url, om_count) = spawn_open_meteo(canned_today_body()).await;
        let state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
        let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
        let cmd = weather_today_command();

        let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
            .await
            .expect("dispatch_weather must succeed for default location");

        // Satellite: weather_fetching interstitial fires for default-location path.
        let recorded = sat_calls.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec!["weather_fetching".to_string()],
            "no-location Voice turn must fire exactly weather_fetching; got {recorded:?}"
        );

        // Geocoder: zero calls (default location bypasses geocoder).
        let geo_qs = geocoder_queries.lock().unwrap().clone();
        assert!(
            geo_qs.is_empty(),
            "geocoder must NOT be called for a no-location command; got {geo_qs:?}"
        );

        // Open-meteo: hit at least once.
        assert!(
            *om_count.lock().unwrap() >= 1,
            "open-meteo must be hit for the default-location path"
        );

        assert_eq!(outcome.result["state"], "ok");
    }

    /// 7.5: Say channel + location override — geocoder and open-meteo called
    /// serially, no satellite calls at all.
    #[tokio::test]
    async fn say_channel_with_location_calls_geocoder_and_openmeteo_serially_no_satellite() {
        let lugano_geocode = json!({"results": [
            {"name": "Lugano", "country_code": "CH", "latitude": 46.0037, "longitude": 8.9511}
        ]});
        let (sat_url, sat_calls) = spawn_satellite_202().await;
        let (geocoder_url, geocoder_queries) = spawn_geocoder(lugano_geocode).await;
        let (om_url, om_queries) = spawn_open_meteo_capturing(canned_today_body()).await;
        let state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
        let ctx = OrchestratorContext::with_channel(state, Channel::Say);
        let cmd = weather_command_with_location("Lugano");

        let _outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
            .await
            .expect("dispatch_weather must succeed for Say+location");

        // Satellite: zero calls.
        let recorded = sat_calls.lock().unwrap().clone();
        assert!(
            recorded.is_empty(),
            "Say channel must NOT touch satellite; got {recorded:?}"
        );

        // Geocoder: exactly one call.
        assert_eq!(
            geocoder_queries.lock().unwrap().len(),
            1,
            "geocoder must be called exactly once"
        );

        // Open-meteo: exactly one call with Lugano lat/lon.
        let om_qs = om_queries.lock().unwrap().clone();
        assert_eq!(
            om_qs.len(),
            1,
            "open-meteo must be called exactly once; got {om_qs:?}"
        );
        let om_q = &om_qs[0];
        assert!(
            om_q.contains("latitude=46.0037"),
            "open-meteo query must include Lugano latitude; got: {om_q}"
        );
        assert!(
            om_q.contains("longitude=8.9511"),
            "open-meteo query must include Lugano longitude; got: {om_q}"
        );
    }

    /// 7.6 Test A: bias list picks in-bias result (CH) over global-rank leader (GB).
    /// Geocoder returns [{Flimston, GB, 51.6, -4.9}, {Flims, CH, 46.83, 9.28}].
    /// Default bias includes CH so open-meteo is hit with 46.83, not 51.6.
    #[tokio::test]
    async fn bias_list_e2e_picks_in_bias_over_global_rank() {
        let geocode_body = json!({"results": [
            {"name": "Flimston", "country_code": "GB", "latitude": 51.6, "longitude": -4.9},
            {"name": "Flims", "country_code": "CH", "latitude": 46.83, "longitude": 9.28}
        ]});
        let (sat_url, _sat_calls) = spawn_satellite_202().await;
        let (geocoder_url, _geocoder_queries) = spawn_geocoder(geocode_body).await;
        let (om_url, om_queries) = spawn_open_meteo_capturing(canned_today_body()).await;
        let state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
        let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
        let cmd = weather_command_with_location("Flims");

        let _outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
            .await
            .expect("dispatch_weather must succeed");

        let om_qs = om_queries.lock().unwrap().clone();
        assert_eq!(
            om_qs.len(),
            1,
            "open-meteo must be called once; got {om_qs:?}"
        );
        let om_q = &om_qs[0];
        assert!(
            om_q.contains("latitude=46.83"),
            "bias must pick CH Flims (lat=46.83), not GB Flimston (lat=51.6); got: {om_q}"
        );
        assert!(
            !om_q.contains("latitude=51.6"),
            "bias must NOT pick GB Flimston; got: {om_q}"
        );
    }

    /// 7.6 Test B: when no result matches the bias list, results[0] is used.
    /// Geocoder returns [{Springfield, US, 39.78, -89.65}, {Springfield, GB, 52.11, -2.05}].
    /// Neither US nor GB is in the default bias [CH,DE,IT,FR,AT], so results[0] wins.
    #[tokio::test]
    async fn bias_list_e2e_falls_back_to_results_0_when_no_match() {
        let geocode_body = json!({"results": [
            {"name": "Springfield", "country_code": "US", "latitude": 39.78, "longitude": -89.65},
            {"name": "Springfield", "country_code": "GB", "latitude": 52.11, "longitude": -2.05}
        ]});
        let (sat_url, _sat_calls) = spawn_satellite_202().await;
        let (geocoder_url, _geocoder_queries) = spawn_geocoder(geocode_body).await;
        let (om_url, om_queries) = spawn_open_meteo_capturing(canned_today_body()).await;
        let state = build_state_with_geocoder(sat_url, &om_url, &geocoder_url);
        let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
        let cmd = weather_command_with_location("Springfield");

        let _outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
            .await
            .expect("dispatch_weather must succeed");

        let om_qs = om_queries.lock().unwrap().clone();
        assert_eq!(
            om_qs.len(),
            1,
            "open-meteo must be called once; got {om_qs:?}"
        );
        let om_q = &om_qs[0];
        assert!(
            om_q.contains("latitude=39.78"),
            "no-bias-match must pick results[0] (US Springfield lat=39.78); got: {om_q}"
        );
        assert!(
            !om_q.contains("latitude=52.11"),
            "must NOT pick results[1] (GB Springfield); got: {om_q}"
        );
    }
}
