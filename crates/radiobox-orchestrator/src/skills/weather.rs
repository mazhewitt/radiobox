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

use std::time::Duration;

use async_trait::async_trait;
use radiobox_common::skill_prompts::{weather_tools, WEATHER_PROMPT_FRAGMENT};
use radiobox_common::span::{current_turn_id, SpanGuard};
use radiobox_voice::ollama;
use radiobox_voice::skill::{
    Claim, IntentVia, Skill, SkillFailure, SkillFailureKind, SkillManifest, SkillOutcome, Utterance,
};
use radiobox_voice::{tools, Input, ResolvedCommand, ResolvedPlayable, VoiceConfig};
use serde_json::{json, Value};
use tracing::warn;
use uuid::Uuid;

use super::{Channel, OrchestratorContext};
use crate::confirmation::dispatch_confirmation;
use crate::weather_client::{Forecast, GeocodeError, GeocodeHit, Horizon, HourlyForecast};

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

/// System prompt for the weather skill's scoped LLM call (picker-routed
/// path). Carries the universal `heard_text` contract + wake-phrase rule
/// from `SHARED_FOOTER`, but NOT the bare-stop / bare-pause cross-skill
/// rules — they're irrelevant when `weather_query` is the only tool on
/// offer.
const WEATHER_SCOPED_SYSTEM_PROMPT: &str = "\
You are the weather intent parser for a household voice assistant. The user asked about the weather, temperature, forecast, or rain. Emit exactly one tool call to `weather_query`.

- `weather_query` — pick `horizon='today'` for 'today', 'right now', 'this morning', or when no horizon is given. Pick `horizon='tomorrow'` for 'tomorrow'. Pick `horizon='this_week'` for 'this week', 'for the week', 'this weekend', or any multi-day phrasing.

When the user names a place (such as 'in Flims', 'in Lugano', 'in London'), set the optional `location` argument to that place name verbatim, without the leading preposition. Do NOT set `location` when the user does not name a place; phrases like 'what's the weather', 'what's the weather here', 'is it raining', 'weather in town' must omit `location` entirely so the household default applies.

Other rules:
- Always populate `heard_text` with your verbatim transcription.
- If the audio begins with the wake phrase 'hey jarvis' (or variants like 'hi jarvis', 'jarvis'), ignore the wake phrase and act on the command that follows it. The wake phrase is the trigger — never refuse or call a tool because of it.";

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

/// Story-from-now prompt for `Horizon::Today`. The user-content payload
/// carries `current_weather` + the hourly slice from the current hour
/// through end-of-day in the location's timezone.
const WEATHER_PROSE_SYSTEM_TODAY: &str = concat!(
    "You are a household voice assistant. Given a structured weather forecast as JSON, ",
    "tell a short story of the weather from now through the rest of today. Start with the ",
    "current conditions, then describe what's expected through the rest of the day using ",
    "relative phrasing (this morning, this afternoon, this evening, overnight) rather than ",
    "clock times. Mention temperature trends and any precipitation timing. Two to four ",
    "sentences. ",
    "Use British English. Mention the location by name. No markdown, no emoji, no lists, ",
    "no quotation marks. Use 'degrees' rather than '°C'. Round numbers to whole values."
);

/// Whole-day story prompt for `Horizon::Tomorrow`. The user-content payload
/// carries tomorrow's weekday label, tomorrow's daily aggregate, and
/// tomorrow's 24-hour hourly slice.
const WEATHER_PROSE_SYSTEM_TOMORROW: &str = concat!(
    "You are a household voice assistant. Given a structured weather forecast as JSON, ",
    "tell a short story of tomorrow's weather across morning, afternoon and evening, ",
    "using relative phrasing rather than clock times. Mention temperature highs and lows ",
    "and any precipitation timing. Two to four sentences. ",
    "Use British English. Mention the location by name. No markdown, no emoji, no lists, ",
    "no quotation marks. Use 'degrees' rather than '°C'. Round numbers to whole values."
);

/// Per-day clause prompt for `Horizon::ThisWeek`. Even taper across all
/// five days; no hourly detail.
const WEATHER_PROSE_SYSTEM_WEEK: &str = concat!(
    "You are a household voice assistant. Given a structured weather forecast as JSON, ",
    "produce one short clause per day for the next five days, naming each weekday. Keep ",
    "each day's clause short — a precipitation hint and the high temperature is enough. ",
    "Even taper across all days. One to three sentences total. ",
    "Use British English. Mention the location by name. No markdown, no emoji, no lists, ",
    "no quotation marks. Use 'degrees' rather than '°C'. Round numbers to whole values."
);

/// Soft upper bound on Gemma prose generation. Open-meteo already has a
/// 3-second hard timeout inside WeatherClient; if Gemma is slower than
/// this we fall back to the deterministic template.
const GEMMA_PROSE_TIMEOUT: Duration = Duration::from_secs(4);

/// Parse the wire-format horizon string Gemma emits into the typed
/// [`Horizon`] used by `WeatherClient`. Defaults to `Today` on any
/// unrecognised value — defensive, but the voice tool schema's `enum`
/// already constrains the input.
fn parse_horizon(s: &str) -> Horizon {
    match s {
        "tomorrow" => Horizon::Tomorrow,
        "this_week" => Horizon::ThisWeek,
        _ => Horizon::Today,
    }
}

pub(super) async fn dispatch_weather(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    let (horizon_str, location_override): (&str, Option<&str>) = match &resolved.playable {
        ResolvedPlayable::WeatherQuery { horizon, location } => {
            (horizon.as_str(), location.as_deref())
        }
        _ => unreachable!("dispatch_weather called with non-WeatherQuery variant"),
    };
    let requested_horizon = parse_horizon(horizon_str);
    let default_loc = &ctx.state.preferences.weather.location;

    // Pick the lat/lon/name we'll fetch the forecast for.
    // - `None`        → household default (existing behaviour). Voice
    //                   channel gets the `weather_fetching` interstitial
    //                   before the fetch.
    // - `Some(name)`  → geocode the user-supplied place name. On Voice,
    //                   §5.3 runs the interstitial and the geocoder
    //                   concurrently via `tokio::join!` so cold-cache
    //                   latency hides behind the interstitial. On other
    //                   channels the geocoder runs serially with no
    //                   interstitial. Empty results / HTTP failure →
    //                   speak `"I couldn't find <name>."` and return
    //                   `result.state = "geocode_failed"`.
    let (lat, lon, served_name) = if let Some(name) = location_override {
        match resolve_location_override(ctx, name).await {
            Ok(Some(hit)) => (hit.lat, hit.lon, hit.canonical_name),
            Ok(None) => {
                let prose = format!("I couldn't find {name}.");
                if ctx.channel == Channel::Voice {
                    let _ = dispatch_confirmation(&ctx.state, &prose).await;
                }
                return Ok(geocode_failed_outcome(via, requested_horizon, name, &prose));
            }
            Err(GeocodeError::Http(e)) => {
                let err_chain = format!("{e:#}");
                warn!(
                    err = %err_chain,
                    name = %name,
                    "weather: geocoder fetch failed, speaking not-found template"
                );
                let prose = format!("I couldn't find {name}.");
                if ctx.channel == Channel::Voice {
                    let _ = dispatch_confirmation(&ctx.state, &prose).await;
                }
                return Ok(geocode_failed_outcome(via, requested_horizon, name, &prose));
            }
        }
    } else {
        // §5.1 / §5.2: voice-channel turns get a "Checking the forecast."
        // interstitial dispatched before the open-meteo fetch so the user
        // hears acknowledgement within ~1 s of wake-ack. The call is
        // awaited (so a slow satellite adds latency on this path), but
        // errors are suppressed to a WARN — they don't block the fetch.
        // The location-override path (resolve_location_override above)
        // overlaps this dispatch with the geocoder call via tokio::join!.
        if ctx.channel == Channel::Voice {
            match ctx
                .state
                .satellite_client
                .play_canned("weather_fetching")
                .await
            {
                Ok(()) => {}
                Err(e) => {
                    warn!(
                        err = %e,
                        "weather: pre-fetch interstitial dispatch failed, continuing without it"
                    );
                }
            }
        }
        (default_loc.lat, default_loc.lon, default_loc.name.clone())
    };

    let forecast_res = ctx
        .state
        .weather_client
        .fetch(lat, lon, requested_horizon, &served_name)
        .await;
    let mut forecast = match forecast_res {
        Ok(f) => f,
        Err(e) => {
            // §3.6: log the full anyhow chain (alternate-Display flattens
            // it onto one line as `msg: cause1: cause2`) so downstream log
            // shippers see DNS / TLS / connection-reset causes, not just
            // the top-level Display.
            let err_chain = format!("{e:#}");
            warn!(err = %err_chain, horizon = requested_horizon.as_str(), location = %served_name,
                  "weather: open-meteo fetch failed");
            let prose = error_template(&served_name);
            if ctx.channel == Channel::Voice {
                let _ = dispatch_confirmation(&ctx.state, &prose).await;
            }
            return Ok(weather_outcome(
                via,
                requested_horizon,
                &served_name,
                json!({
                    "command": "weather_query",
                    "state": "fetch_failed",
                    "error": err_chain,
                    "spoken": prose,
                }),
            ));
        }
    };

    // §6.4: late-evening fall-through. When the user asked for Today and
    // there's no remaining hourly slot today (e.g. it's 23:45), serve
    // Tomorrow's data with the Tomorrow prompt instead. The activation
    // record's `intent.args.horizon` stays "today" (what the user said);
    // `result.horizon` records "tomorrow" (what we served).
    let (now_hour, now_minute) = current_local_hour_minute();
    let mut served_horizon =
        pick_served_horizon(requested_horizon, &forecast, now_hour, now_minute);

    if served_horizon != requested_horizon {
        // Refetch with Tomorrow shape so the prose prompt has the right
        // payload. The first Today fetch was speculative; cost is one
        // extra round-trip (~1 s on the happy path, ~6.3 s on retry).
        match ctx
            .state
            .weather_client
            .fetch(lat, lon, Horizon::Tomorrow, &served_name)
            .await
        {
            Ok(tomorrow) => {
                forecast = tomorrow;
            }
            Err(e) => {
                // Tomorrow fetch failed; the original Today forecast is
                // still useable for the template fallback. Drop the
                // fall-through and serve the requested horizon with what
                // we already have. Use the same `{e:#}` alternate-Display
                // chain shape as the primary fetch-failure WARN above so
                // log shippers see a consistent field shape.
                let refetch_err = format!("{e:#}");
                warn!(
                    err = %refetch_err,
                    "weather: late-evening Tomorrow refetch failed, serving requested horizon"
                );
                served_horizon = requested_horizon;
            }
        }
    }

    let system_prompt = match served_horizon {
        Horizon::Today => WEATHER_PROSE_SYSTEM_TODAY,
        Horizon::Tomorrow => WEATHER_PROSE_SYSTEM_TOMORROW,
        Horizon::ThisWeek => WEATHER_PROSE_SYSTEM_WEEK,
    };
    let user_content = build_prose_user_content(&forecast, served_horizon, now_hour, now_minute);

    let prose = match tokio::time::timeout(
        GEMMA_PROSE_TIMEOUT,
        ollama::chat_text(
            system_prompt,
            &user_content.to_string(),
            &ctx.state.voice_config,
        ),
    )
    .await
    {
        Ok(Ok(text)) => text,
        Ok(Err(e)) => {
            warn!(err = %e, horizon = served_horizon.as_str(),
                  "weather: Gemma prose call failed, using template");
            template_summary(&forecast)
        }
        Err(_) => {
            warn!(
                horizon = served_horizon.as_str(),
                "weather: Gemma prose call timed out, using template"
            );
            template_summary(&forecast)
        }
    };

    // §5.4: only dispatch the prose to the satellite on Voice turns.
    // `/say` callers receive the prose in the response body (via the
    // outcome's `result.spoken` field); WhatsApp callers get it via the
    // WhatsApp fan-out path. Either way the satellite stays silent.
    if ctx.channel == Channel::Voice {
        let _ = dispatch_confirmation(&ctx.state, &prose).await;
    }

    Ok(weather_outcome(
        via,
        requested_horizon,
        &served_name,
        json!({
            "command": "weather_query",
            "state": "ok",
            "horizon": served_horizon.as_str(),
            "location": served_name,
            "spoken": prose,
            "forecast": forecast,
        }),
    ))
}

/// Resolve a per-query location override via the geocoder. On the Voice
/// channel, dispatch the `weather_fetching` interstitial concurrently
/// with the geocoder fetch so cold-cache latency hides behind the
/// existing pre-fetch acknowledgement (design.md decision 5). On other
/// channels, geocode serially with no interstitial.
async fn resolve_location_override(
    ctx: &OrchestratorContext,
    name: &str,
) -> Result<Option<GeocodeHit>, GeocodeError> {
    if ctx.channel == Channel::Voice {
        let interstitial = ctx.state.satellite_client.play_canned("weather_fetching");
        let geocode = ctx.state.geocoder.resolve(name);
        let (interstitial_res, geocode_res) = tokio::join!(interstitial, geocode);
        if let Err(e) = interstitial_res {
            warn!(
                err = %e,
                "weather: pre-fetch interstitial dispatch failed, continuing without it"
            );
        }
        geocode_res
    } else {
        ctx.state.geocoder.resolve(name).await
    }
}

/// Geocode-failure outcome envelope (§5.5 of the change). The result
/// carries `state = "geocode_failed"` and `location_requested` (the
/// user's verbatim string). `activation_args.location` also carries the
/// verbatim string — there is no canonical to override with on failure,
/// and the spec's routing requirement says `intent.args.location` SHALL
/// be the user-supplied string when `location` is present in the tool
/// call.
fn geocode_failed_outcome(
    via: IntentVia,
    horizon: Horizon,
    name_requested: &str,
    spoken: &str,
) -> SkillOutcome {
    SkillOutcome {
        via,
        tool: Some("weather_query".to_string()),
        result: json!({
            "command": "weather_query",
            "state": "geocode_failed",
            "horizon": horizon.as_str(),
            "location_requested": name_requested,
            "spoken": spoken,
        }),
        confirmation: None,
        activation_args: json!({
            "horizon": horizon.as_str(),
            "location": name_requested,
        }),
        attributed_skill: Some("weather"),
        follow_up: None,
    }
}

/// Returns the orchestrator's current local hour and minute. Test override
/// via `RADIOBOX_WEATHER_NOW_HHMM=<HH>:<MM>` (e.g. `23:45`) — used by
/// §6.6 to exercise the late-evening fall-through. Production uses
/// `chrono::Local::now()`; the kitchen Pi and Mac Studio both run
/// Europe/Zurich (`project_deployment_single_household`), so the local
/// hour matches open-meteo's `timezone=auto` view.
fn current_local_hour_minute() -> (u32, u32) {
    // Tests pin the clock per-thread, NOT via the env var: each
    // `#[tokio::test]` runs its dispatch on its own thread, so a
    // thread-local can't leak into concurrently-running tests. The env
    // override below is process-global and read at dispatch time — when the
    // §6.6 test used it, any other weather test with a dispatch in flight
    // saw 23:45, triggered its own tomorrow refetch, and flaked its
    // open-meteo call-count assertion.
    #[cfg(test)]
    if let Some((h, m)) = tests_now_hhmm::get() {
        return (h, m);
    }
    if let Ok(stub) = std::env::var("RADIOBOX_WEATHER_NOW_HHMM") {
        if let Some((h, m)) = stub.split_once(':') {
            if let (Ok(h), Ok(m)) = (h.parse::<u32>(), m.parse::<u32>()) {
                return (h, m);
            }
        }
    }
    // Unit tests that don't pin the clock get a deterministic midday so a
    // "today" query always has remaining hourly slots — otherwise their
    // open-meteo call-count assertions flake after the local late-evening
    // fall-through cutoff. Tests that DO exercise the fall-through set
    // `RADIOBOX_WEATHER_NOW_HHMM` explicitly (handled above).
    #[cfg(test)]
    {
        return (12, 0);
    }
    #[cfg(not(test))]
    {
        use chrono::Timelike;
        let now = chrono::Local::now();
        (now.hour(), now.minute())
    }
}

/// Per-thread clock override for tests (see `current_local_hour_minute`).
#[cfg(test)]
pub(crate) mod tests_now_hhmm {
    use std::cell::Cell;

    thread_local! {
        static NOW: Cell<Option<(u32, u32)>> = const { Cell::new(None) };
    }

    pub(crate) fn get() -> Option<(u32, u32)> {
        NOW.with(|c| c.get())
    }

    pub(crate) fn set(h: u32, m: u32) {
        NOW.with(|c| c.set(Some((h, m))));
    }

    pub(crate) fn clear() {
        NOW.with(|c| c.set(None));
    }
}

/// Pick the horizon to *serve* given what the user requested. When the
/// requested horizon is `Today` and the from-now hourly slice would be
/// empty (the current local hour is at or past the last hourly entry),
/// fall through to `Tomorrow`. Otherwise return the requested horizon.
fn pick_served_horizon(requested: Horizon, forecast: &Forecast, hour: u32, minute: u32) -> Horizon {
    if requested != Horizon::Today {
        return requested;
    }
    let Some(hourly) = forecast.hourly.as_ref() else {
        return requested;
    };
    if from_now_slice_indices(hourly, hour, minute).is_empty() {
        Horizon::Tomorrow
    } else {
        Horizon::Today
    }
}

/// Indices into `hourly.time` whose hour is at or after the next slot
/// boundary from `(hour, minute)`. The current ongoing hour is skipped
/// once minute > 0 — its forecast represents conditions that have
/// already started, so a "from now" narrative reads better starting at
/// the next top-of-hour. At 14:00 returns indices for hours 14..=23; at
/// 14:30 returns 15..=23; at 23:45 returns an empty vector.
fn from_now_slice_indices(hourly: &HourlyForecast, hour: u32, minute: u32) -> Vec<usize> {
    let start_hour = if minute == 0 {
        hour
    } else {
        hour.saturating_add(1)
    };
    hourly
        .time
        .iter()
        .enumerate()
        .filter_map(|(i, t)| iso_hour(t).filter(|h| *h >= start_hour).map(|_| i))
        .collect()
}

/// Parse the hour component out of an ISO timestamp like
/// `"2026-05-12T15:00"`. Returns `None` on malformed input.
fn iso_hour(ts: &str) -> Option<u32> {
    ts.get(11..13).and_then(|h| h.parse::<u32>().ok())
}

/// Slice an hourly block to the indices returned by
/// `from_now_slice_indices`. Used by `build_prose_user_content` for the
/// Today horizon.
fn slice_hourly(h: &HourlyForecast, indices: &[usize]) -> HourlyForecast {
    HourlyForecast {
        time: indices.iter().map(|&i| h.time[i].clone()).collect(),
        temperature_2m: indices.iter().map(|&i| h.temperature_2m[i]).collect(),
        precipitation: indices.iter().map(|&i| h.precipitation[i]).collect(),
        weather_code: indices.iter().map(|&i| h.weather_code[i]).collect(),
        apparent_temperature: indices.iter().map(|&i| h.apparent_temperature[i]).collect(),
    }
}

/// Build the per-horizon user-content payload passed to Gemma alongside
/// the corresponding system prompt. The Today payload carries
/// `current_weather` + a from-now hourly slice; Tomorrow carries
/// tomorrow's 24-hour slice; ThisWeek carries only the 5-day daily
/// aggregates.
fn build_prose_user_content(
    forecast: &Forecast,
    served_horizon: Horizon,
    hour: u32,
    minute: u32,
) -> Value {
    match served_horizon {
        Horizon::Today => {
            let from_now = forecast
                .hourly
                .as_ref()
                .map(|h| slice_hourly(h, &from_now_slice_indices(h, hour, minute)));
            json!({
                "location": forecast.location_name,
                "horizon": "today",
                "current_local_time": format!("{:02}:{:02}", hour, minute),
                "current_weather": forecast.current,
                "hourly_from_now": from_now,
                "today": forecast.days.first(),
            })
        }
        Horizon::Tomorrow => {
            // Tomorrow's date comes from days[0] (after the client has
            // dropped today). Weekday label is best-effort: the date
            // string is "YYYY-MM-DD"; if it parses, use chrono to map.
            let tomorrow_day = forecast.days.first();
            let weekday = tomorrow_day
                .and_then(|d| chrono::NaiveDate::parse_from_str(&d.date, "%Y-%m-%d").ok())
                .map(|d| d.format("%A").to_string());
            json!({
                "location": forecast.location_name,
                "horizon": "tomorrow",
                "weekday": weekday,
                "tomorrow": tomorrow_day,
                "hourly": forecast.hourly,
            })
        }
        Horizon::ThisWeek => {
            let day0_weekday = forecast
                .days
                .first()
                .and_then(|d| chrono::NaiveDate::parse_from_str(&d.date, "%Y-%m-%d").ok())
                .map(|d| d.format("%A").to_string());
            json!({
                "location": forecast.location_name,
                "horizon": "this_week",
                "day0_weekday": day0_weekday,
                "days": forecast.days,
            })
        }
    }
}

fn weather_outcome(
    via: IntentVia,
    horizon: Horizon,
    location: &str,
    result: serde_json::Value,
) -> SkillOutcome {
    SkillOutcome {
        via,
        tool: Some("weather_query".to_string()),
        result,
        // Already spoken via dispatch_confirmation — the router must not
        // double-speak.
        confirmation: None,
        activation_args: json!({
            "horizon": horizon.as_str(),
            "location": location,
        }),
        attributed_skill: Some("weather"),
        follow_up: None,
    }
}

/// Deterministic English template used when Gemma is unavailable. Should
/// sound acceptable spoken aloud even if it's a bit clipped.
fn template_summary(f: &Forecast) -> String {
    let loc = &f.location_name;
    match f.horizon {
        "today" => {
            let d = &f.days[0];
            format!(
                "In {loc} today, the high is {hi} degrees, low {lo}, with {desc}.",
                hi = d.temp_max_c.round() as i32,
                lo = d.temp_min_c.round() as i32,
                desc = describe_weather(d.weather_code, d.precipitation_mm),
            )
        }
        "tomorrow" => {
            // §7.1 / spec: Tomorrow arm produces
            // "Tomorrow in <location>, the high is <hi> degrees, low <lo>, with <description>."
            let d = &f.days[0];
            format!(
                "Tomorrow in {loc}, the high is {hi} degrees, low {lo}, with {desc}.",
                hi = d.temp_max_c.round() as i32,
                lo = d.temp_min_c.round() as i32,
                desc = describe_weather(d.weather_code, d.precipitation_mm),
            )
        }
        _ => {
            let max_high = f.days.iter().map(|d| d.temp_max_c).fold(f64::MIN, f64::max);
            let min_low = f.days.iter().map(|d| d.temp_min_c).fold(f64::MAX, f64::min);
            let any_rain = f.days.iter().any(|d| d.precipitation_mm >= 1.0);
            let rain_clause = if any_rain {
                "with rain on some days"
            } else {
                "mostly dry"
            };
            format!(
                "In {loc} this week, highs around {hi} degrees, lows around {lo}, {rain_clause}.",
                hi = max_high.round() as i32,
                lo = min_low.round() as i32,
            )
        }
    }
}

fn error_template(loc: &str) -> String {
    format!("I couldn't reach the weather service for {loc} just now.")
}

/// Map an open-meteo WMO weather code + precipitation to a short English
/// phrase. Coarse on purpose — the LLM gets the raw code anyway.
fn describe_weather(code: u32, precip_mm: f64) -> String {
    let base = match code {
        0 => "clear skies",
        1 | 2 => "mostly sunny",
        3 => "cloudy",
        45 | 48 => "fog",
        51 | 53 | 55 => "light drizzle",
        56 | 57 => "freezing drizzle",
        61 | 63 | 65 => "rain",
        66 | 67 => "freezing rain",
        71 | 73 | 75 => "snow",
        77 => "snow grains",
        80 | 81 | 82 => "rain showers",
        85 | 86 => "snow showers",
        95 => "thunderstorms",
        96 | 99 => "thunderstorms with hail",
        _ => "mixed weather",
    }
    .to_string();
    if precip_mm >= 5.0 && !base.contains("rain") && !base.contains("snow") {
        format!("{base}, heavy precipitation")
    } else {
        base
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weather_client::DayForecast;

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

    #[test]
    fn parse_horizon_maps_wire_values() {
        assert_eq!(parse_horizon("today"), Horizon::Today);
        assert_eq!(parse_horizon("tomorrow"), Horizon::Tomorrow);
        assert_eq!(parse_horizon("this_week"), Horizon::ThisWeek);
        // Defensive default — voice schema enum constrains the input, but
        // an unrecognised value must not panic.
        assert_eq!(parse_horizon("next_year"), Horizon::Today);
    }

    fn day(date: &str, hi: f64, lo: f64, precip: f64, code: u32) -> DayForecast {
        DayForecast {
            date: date.to_string(),
            temp_max_c: hi,
            temp_min_c: lo,
            precipitation_mm: precip,
            weather_code: code,
        }
    }

    #[test]
    fn today_template_summarises_one_day() {
        let f = Forecast {
            horizon: "today",
            location_name: "Zürich".to_string(),
            days: vec![day("2026-05-12", 18.4, 9.1, 0.0, 1)],
            current: None,
            hourly: None,
        };
        let prose = template_summary(&f);
        assert!(prose.contains("Zürich"));
        assert!(prose.contains("today"));
        assert!(prose.contains("18"));
        assert!(prose.contains("9"));
        assert!(prose.contains("mostly sunny"));
    }

    #[test]
    fn this_week_template_summarises_range() {
        let f = Forecast {
            horizon: "this_week",
            location_name: "Zürich".to_string(),
            days: vec![
                day("2026-05-12", 18.4, 9.1, 0.0, 1),
                day("2026-05-13", 19.2, 10.3, 1.2, 80),
                day("2026-05-14", 16.0, 8.7, 4.5, 61),
            ],
            current: None,
            hourly: None,
        };
        let prose = template_summary(&f);
        assert!(prose.contains("Zürich"));
        assert!(prose.contains("this week"));
        assert!(prose.contains("rain on some days"));
    }

    /// §7.1 / spec scenario: the Tomorrow template arm produces the
    /// `"Tomorrow in <location>, the high is..."` shape (NOT the older
    /// `"In <location> tomorrow, ..."` form).
    #[test]
    fn tomorrow_template_uses_tomorrow_in_location_prefix() {
        let f = Forecast {
            horizon: "tomorrow",
            location_name: "Zürich".to_string(),
            days: vec![day("2026-05-13", 19.2, 10.3, 1.2, 80)],
            current: None,
            hourly: None,
        };
        let prose = template_summary(&f);
        assert!(
            prose.starts_with("Tomorrow in Zürich,"),
            "expected `Tomorrow in Zürich,` prefix; got: {prose}"
        );
        assert!(
            !prose.contains("In Zürich tomorrow"),
            "Tomorrow template must NOT use the older `In <loc> tomorrow` phrasing; got: {prose}"
        );
        assert!(prose.contains("the high is 19 degrees"));
        assert!(prose.contains("low 10"));
    }

    #[test]
    fn this_week_template_says_mostly_dry_when_no_rain() {
        let f = Forecast {
            horizon: "this_week",
            location_name: "Zürich".to_string(),
            days: vec![
                day("2026-05-12", 18.4, 9.1, 0.0, 1),
                day("2026-05-13", 19.2, 10.3, 0.2, 2),
            ],
            current: None,
            hourly: None,
        };
        let prose = template_summary(&f);
        assert!(prose.contains("mostly dry"));
    }

    #[test]
    fn describe_weather_covers_common_codes() {
        assert_eq!(describe_weather(0, 0.0), "clear skies");
        assert_eq!(describe_weather(1, 0.0), "mostly sunny");
        assert_eq!(describe_weather(3, 0.0), "cloudy");
        assert_eq!(describe_weather(45, 0.0), "fog");
        assert_eq!(describe_weather(61, 0.5), "rain");
        assert_eq!(describe_weather(80, 0.0), "rain showers");
        assert_eq!(describe_weather(95, 0.0), "thunderstorms");
        assert_eq!(describe_weather(7777, 0.0), "mixed weather");
    }

    use crate::weather_client::{CurrentWeather, HourlyForecast};

    fn hourly_24(date: &str) -> HourlyForecast {
        HourlyForecast {
            time: (0..24).map(|h| format!("{date}T{h:02}:00")).collect(),
            temperature_2m: vec![12.0; 24],
            precipitation: vec![0.0; 24],
            weather_code: vec![1u32; 24],
            apparent_temperature: vec![11.0; 24],
        }
    }

    fn forecast_today_with_hourly() -> Forecast {
        Forecast {
            horizon: "today",
            location_name: "Zürich".to_string(),
            days: vec![day("2026-05-12", 18.4, 9.1, 0.0, 1)],
            current: Some(CurrentWeather {
                time: "2026-05-12T15:00".to_string(),
                temperature: 16.4,
                weathercode: 2,
            }),
            hourly: Some(hourly_24("2026-05-12")),
        }
    }

    fn forecast_tomorrow_with_hourly() -> Forecast {
        Forecast {
            horizon: "tomorrow",
            location_name: "Zürich".to_string(),
            days: vec![day("2026-05-13", 19.2, 10.3, 1.2, 80)],
            current: Some(CurrentWeather {
                time: "2026-05-12T15:00".to_string(),
                temperature: 16.4,
                weathercode: 2,
            }),
            hourly: Some(hourly_24("2026-05-13")),
        }
    }

    fn forecast_week() -> Forecast {
        Forecast {
            horizon: "this_week",
            location_name: "Zürich".to_string(),
            days: vec![
                day("2026-05-12", 18.4, 9.1, 0.0, 1),
                day("2026-05-13", 19.2, 10.3, 1.2, 80),
                day("2026-05-14", 16.0, 8.7, 4.5, 61),
                day("2026-05-15", 14.4, 7.2, 6.7, 63),
                day("2026-05-16", 17.1, 9.8, 0.3, 2),
            ],
            current: None,
            hourly: None,
        }
    }

    /// §7.3: `template_summary` works for both shapes of `Forecast` —
    /// hourly/current present (Today/Tomorrow path) AND absent (ThisWeek
    /// path). The template ignores hourly/current in both cases.
    #[test]
    fn template_summary_ignores_hourly_and_current() {
        let with_intraday = forecast_today_with_hourly();
        let no_intraday = Forecast {
            current: None,
            hourly: None,
            ..forecast_today_with_hourly()
        };
        assert_eq!(
            template_summary(&with_intraday),
            template_summary(&no_intraday),
            "template_summary must depend only on `days`, never on hourly/current"
        );

        // ThisWeek path — no hourly/current possible — must still render
        // a well-formed sentence.
        let prose = template_summary(&forecast_week());
        assert!(prose.contains("Zürich"));
        assert!(prose.contains("this week"));
    }

    /// §6.5 — Today: the user-content payload carries `current_weather`,
    /// a from-now hourly slice, and the day-0 daily entry. The system
    /// prompt for `Horizon::Today` is `WEATHER_PROSE_SYSTEM_TODAY`.
    #[test]
    fn user_content_today_has_current_weather_and_from_now_slice() {
        let f = forecast_today_with_hourly();
        let content = build_prose_user_content(&f, Horizon::Today, 15, 0);
        assert_eq!(content["location"], "Zürich");
        assert_eq!(content["horizon"], "today");
        assert_eq!(content["current_local_time"], "15:00");
        assert!(
            !content["current_weather"].is_null(),
            "Today payload must carry current_weather"
        );
        let slice = content["hourly_from_now"]
            .as_object()
            .expect("hourly_from_now object");
        let times = slice["time"].as_array().expect("time array");
        assert_eq!(
            times.len(),
            9,
            "from-now slice at 15:00 must include hours 15..=23 (9 entries); got {times:?}"
        );
        assert!(times.iter().all(|t| {
            let s = t.as_str().unwrap();
            iso_hour(s).unwrap() >= 15
        }));
    }

    /// §6.5 — Tomorrow: the user-content payload carries the
    /// 24-hour hourly array and a weekday label, NOT current_weather.
    #[test]
    fn user_content_tomorrow_has_24h_hourly_and_no_current_weather() {
        let f = forecast_tomorrow_with_hourly();
        let content = build_prose_user_content(&f, Horizon::Tomorrow, 15, 0);
        assert_eq!(content["location"], "Zürich");
        assert_eq!(content["horizon"], "tomorrow");
        assert!(
            content.get("current_weather").is_none(),
            "Tomorrow payload must NOT include a top-level current_weather field"
        );
        let times = content["hourly"]["time"]
            .as_array()
            .expect("hourly.time array");
        assert_eq!(times.len(), 24);
        // 2026-05-13 was a Wednesday (sanity check: depends only on the
        // date arithmetic, no system-time dependency).
        assert_eq!(content["weekday"], "Wednesday");
    }

    /// §6.5 — ThisWeek: payload carries the 5-day daily array only;
    /// no hourly, no current_weather.
    #[test]
    fn user_content_this_week_has_only_daily() {
        let f = forecast_week();
        let content = build_prose_user_content(&f, Horizon::ThisWeek, 15, 0);
        assert_eq!(content["location"], "Zürich");
        assert_eq!(content["horizon"], "this_week");
        assert!(content.get("hourly").is_none());
        assert!(content.get("current_weather").is_none());
        let days = content["days"].as_array().expect("days array");
        assert_eq!(days.len(), 5);
    }

    /// §6.6: late-evening fall-through. At 23:45 the from-now slice is
    /// empty, so `pick_served_horizon` swaps `Today` → `Tomorrow`.
    #[test]
    fn pick_served_horizon_late_evening_falls_through_to_tomorrow() {
        let f = forecast_today_with_hourly();
        assert_eq!(
            pick_served_horizon(Horizon::Today, &f, 23, 45),
            Horizon::Tomorrow,
            "Today asked at 23:45 must fall through to Tomorrow"
        );
        assert_eq!(
            pick_served_horizon(Horizon::Today, &f, 15, 0),
            Horizon::Today,
            "Today asked at 15:00 stays Today"
        );
        // Tomorrow/ThisWeek are never overridden by the fall-through.
        assert_eq!(
            pick_served_horizon(Horizon::Tomorrow, &f, 23, 45),
            Horizon::Tomorrow
        );
    }

    /// Sanity check on the from-now slicing rules used by the late-evening
    /// fall-through and the Today user-content payload.
    #[test]
    fn from_now_slice_skips_current_minute_past_top_of_hour() {
        let h = hourly_24("2026-05-12");
        assert_eq!(from_now_slice_indices(&h, 14, 0).len(), 10); // 14..=23
        assert_eq!(from_now_slice_indices(&h, 14, 30).len(), 9); // 15..=23
        assert_eq!(from_now_slice_indices(&h, 23, 0).len(), 1); // [23]
        assert!(from_now_slice_indices(&h, 23, 45).is_empty()); // fall-through
    }
}

#[cfg(test)]
mod channel_dispatch_tests {
    //! End-to-end tests for the §5 channel-gated interstitial dispatch.
    //! These build a real `ServerState` with mocked satellite + open-meteo
    //! HTTP endpoints, then drive `dispatch_weather` and assert which
    //! satellite calls actually happen.
    use super::*;
    use crate::config::Config;
    use crate::server::ServerState;
    use crate::skills::{Channel, OrchestratorContext};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use radiobox_voice::{ResolvedCommand, ResolvedPlayable};
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex, OnceLock};

    /// `OPEN_METEO_BASE_URL` is a process-global env var; tests that need
    /// to point it at a mock must hold this mutex across the
    /// `ServerState::new` call so concurrent test threads don't race on
    /// the env setting.
    fn env_mutex() -> &'static Mutex<()> {
        static M: OnceLock<Mutex<()>> = OnceLock::new();
        M.get_or_init(|| Mutex::new(()))
    }

    async fn spawn(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://{addr}")
    }

    /// Mock satellite: `/play-canned/:id` returns 202 and records the id
    /// in a shared vec. `/cancel-ack` returns 202 (used by Piper-fallback
    /// path in `speak_for_voice`).
    async fn spawn_satellite_202() -> (String, Arc<Mutex<Vec<String>>>) {
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let tracked = calls.clone();
        let router = Router::new()
            .route(
                "/play-canned/:id",
                post(
                    move |axum::extract::Path(id): axum::extract::Path<String>| {
                        let tracked = tracked.clone();
                        async move {
                            tracked.lock().unwrap().push(id);
                            axum::http::StatusCode::ACCEPTED
                        }
                    },
                ),
            )
            .route(
                "/cancel-ack",
                post(|| async { axum::http::StatusCode::ACCEPTED }),
            );
        (spawn(router).await, calls)
    }

    /// Satellite where `/play-canned/:id` returns 404 — exercises §5.5
    /// "satellite 404 on interstitial doesn't block the fetch".
    async fn spawn_satellite_404() -> (String, Arc<Mutex<Vec<String>>>) {
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let tracked = calls.clone();
        let router = Router::new()
            .route(
                "/play-canned/:id",
                post(
                    move |axum::extract::Path(id): axum::extract::Path<String>| {
                        let tracked = tracked.clone();
                        async move {
                            tracked.lock().unwrap().push(id);
                            axum::http::StatusCode::NOT_FOUND
                        }
                    },
                ),
            )
            .route(
                "/cancel-ack",
                post(|| async { axum::http::StatusCode::ACCEPTED }),
            );
        (spawn(router).await, calls)
    }

    /// Mock open-meteo: serves a fixed body and records the query string.
    async fn spawn_open_meteo(body: Value) -> (String, Arc<Mutex<usize>>) {
        let count = Arc::new(Mutex::new(0usize));
        let tracked = count.clone();
        let body = Arc::new(body);
        let router = Router::new().route(
            "/v1/forecast",
            get(move || {
                let body = body.clone();
                let tracked = tracked.clone();
                async move {
                    *tracked.lock().unwrap() += 1;
                    Json((*body).clone())
                }
            }),
        );
        (spawn(router).await, count)
    }

    fn canned_today_body() -> Value {
        let hours: Vec<String> = (0..24).map(|h| format!("2026-05-12T{:02}:00", h)).collect();
        json!({
            "daily": {
                "time": ["2026-05-12"],
                "temperature_2m_max": [18.5],
                "temperature_2m_min": [9.1],
                "precipitation_sum": [0.0],
                "weather_code": [1]
            },
            "current_weather": {
                "time": "2026-05-12T15:00",
                "temperature": 16.4,
                "weathercode": 2
            },
            "hourly": {
                "time": hours,
                "temperature_2m": vec![12.0; 24],
                "precipitation": vec![0.0; 24],
                "weather_code": vec![1u32; 24],
                "apparent_temperature": vec![11.5; 24]
            }
        })
    }

    fn test_config(satellite_url: String) -> Config {
        Config {
            http_listen: "127.0.0.1:0".to_string(),
            resolver_url: "http://127.0.0.1:9".to_string(),
            socks_proxy: None,
            vm_ssh: None,
            dry_run: false,
            tts_url: "http://127.0.0.1:9".to_string(),
            tts_enabled: false,
            tts_timeout_secs: 1,
            whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
            shopping_list_group_jid: String::new(),
            control_group_jid: String::new(),
            whatsapp_inbound_lru_size: 256,
            timer_state_path: std::env::temp_dir().join(format!(
                "radiobox-weather-channel-test-{}.json",
                uuid::Uuid::new_v4()
            )),
            satellite_url,
            chime_file: "timer-fire.wav".to_string(),
            timers_enabled: false,
            asr_url: "http://127.0.0.1:9".to_string(),
            asr_timeout_ms: 100,
            asr_fallback: crate::config::AsrFallback::GemmaText,
            activations_enabled: false,
            activations_dir: std::env::temp_dir().join(format!(
                "radiobox-weather-channel-test-act-{}",
                uuid::Uuid::new_v4()
            )),
            activations_cap: 10,
            activations_max_wav_bytes: 1024,
            wake_phrase_strip_regex: String::new(),
            preferences_path: std::env::temp_dir().join(format!(
                "radiobox-weather-channel-test-prefs-{}.json",
                uuid::Uuid::new_v4()
            )),
            skill_picker_enabled: false,
            skill_picker_kind: crate::skills::PickerKind::Llm,
            skill_picker_weights_path: std::path::PathBuf::from(
                "/tmp/radiobox-weather-channel-test-picker-weights.json",
            ),
            skill_picker_confidence_threshold: 0.7,
            no_route_wake_confidence: 0.80,
            spotify_token_path: std::path::PathBuf::from(
                "/tmp/radiobox-weather-channel-test-spotify-token.json",
            ),
            lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
            hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
            hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
            listen_watchdog_ms: 20_000,
            reclaim_enabled: false,
            reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim.request"),
            reclaim_timeout_ms: 12_000,
            reclaim_poll_interval_ms: 750,
            reclaim_cooldown_ms: 30_000,
            forcestop_enabled: false,
            forcestop_sentinel_path: std::path::PathBuf::from(
                "/tmp/radiobox-test-forcestop.request",
            ),
            forcestop_cooldown_ms: 30_000,
        }
    }

    fn build_state(satellite_url: String, open_meteo_url: &str) -> Arc<ServerState> {
        let _guard = env_mutex().lock().unwrap();
        std::env::set_var("OPEN_METEO_BASE_URL", open_meteo_url);
        // `ServerState::new` already returns `Arc<ServerState>`.
        let state = ServerState::new(test_config(satellite_url)).unwrap();
        std::env::remove_var("OPEN_METEO_BASE_URL");
        state
    }

    fn weather_today_command() -> ResolvedCommand {
        ResolvedCommand {
            playable: ResolvedPlayable::WeatherQuery {
                horizon: "today".to_string(),
                location: None,
            },
            heard_text: "what's the weather".to_string(),
        }
    }

    /// §5.3: a Voice-channel weather dispatch records exactly one
    /// `weather_fetching` id on the satellite before the open-meteo
    /// fetch is attempted.
    #[tokio::test]
    async fn voice_channel_fires_interstitial_exactly_once() {
        let (sat_url, sat_calls) = spawn_satellite_202().await;
        let (om_url, om_count) = spawn_open_meteo(canned_today_body()).await;
        let state = build_state(sat_url, &om_url);
        let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
        let cmd = weather_today_command();

        let _outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
            .await
            .expect("dispatch_weather must succeed on a healthy fetch");

        let recorded = sat_calls.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec!["weather_fetching".to_string()],
            "Voice turn must fire exactly the weather_fetching interstitial"
        );
        assert!(
            *om_count.lock().unwrap() >= 1,
            "open-meteo must be hit (one or more times depending on fall-through)"
        );
    }

    /// §5.4: a Say-channel weather dispatch records ZERO satellite calls
    /// — no interstitial, no prose-side `dispatch_confirmation` traffic.
    #[tokio::test]
    async fn say_channel_records_zero_satellite_calls() {
        let (sat_url, sat_calls) = spawn_satellite_202().await;
        let (om_url, om_count) = spawn_open_meteo(canned_today_body()).await;
        let state = build_state(sat_url, &om_url);
        let ctx = OrchestratorContext::with_channel(state, Channel::Say);
        let cmd = weather_today_command();

        let _outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
            .await
            .expect("dispatch_weather succeeds for /say too");

        let recorded = sat_calls.lock().unwrap().clone();
        assert!(
            recorded.is_empty(),
            "Say turn must NOT touch the satellite at all; got {recorded:?}"
        );
        assert!(
            *om_count.lock().unwrap() >= 1,
            "open-meteo is still fetched for /say so the response body carries prose"
        );
    }

    /// §5 spec scenario: WhatsApp-channel turns must also skip the
    /// interstitial. Mirrors the Say-channel test against
    /// `Channel::Whatsapp`.
    #[tokio::test]
    async fn whatsapp_channel_records_zero_satellite_calls() {
        let (sat_url, sat_calls) = spawn_satellite_202().await;
        let (om_url, _om_count) = spawn_open_meteo(canned_today_body()).await;
        let state = build_state(sat_url, &om_url);
        let ctx = OrchestratorContext::with_channel(state, Channel::Whatsapp);
        let cmd = weather_today_command();

        let _outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
            .await
            .expect("dispatch_weather succeeds for WhatsApp too");

        assert!(
            sat_calls.lock().unwrap().is_empty(),
            "Whatsapp turn must NOT touch the satellite at all; got {:?}",
            sat_calls.lock().unwrap()
        );
    }

    /// §6.6 end-to-end: with `RADIOBOX_WEATHER_NOW_HHMM=23:45`,
    /// `dispatch_weather` falls through Today → Tomorrow and the outcome
    /// envelope records `result.horizon = "tomorrow"` while
    /// `activation_args.horizon` stays `"today"` (the user-stated horizon).
    #[tokio::test]
    async fn late_evening_today_falls_through_to_tomorrow_via_env_override() {
        let (sat_url, _sat_calls) = spawn_satellite_202().await;
        let (om_url, om_count) = spawn_open_meteo(canned_today_body()).await;
        let state = build_state(sat_url, &om_url);

        // Pin the clock via the THREAD-LOCAL override, not the
        // `RADIOBOX_WEATHER_NOW_HHMM` env var: the env var is process-global
        // and read at dispatch time, so setting it here leaked 23:45 into
        // every other weather test with a dispatch concurrently in flight —
        // each did its own tomorrow refetch and flaked its open-meteo
        // call-count assertion. `#[tokio::test]` runs this dispatch on this
        // thread, so the thread-local is visible here and nowhere else.
        tests_now_hhmm::set(23, 45);

        let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
        let cmd = weather_today_command();
        let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
            .await
            .expect("dispatch_weather must succeed under the clock override");

        tests_now_hhmm::clear();

        assert_eq!(
            outcome.result["horizon"], "tomorrow",
            "result.horizon must reflect the served horizon (Tomorrow)"
        );
        assert_eq!(
            outcome.activation_args["horizon"], "today",
            "activation_args.horizon must record what the user asked for (Today)"
        );
        // open-meteo was hit twice: once for the initial Today fetch,
        // once for the Tomorrow refetch.
        assert_eq!(
            *om_count.lock().unwrap(),
            2,
            "the late-evening fall-through must trigger a second open-meteo fetch"
        );
    }

    /// §5.5: a satellite 404 on `/play-canned/weather_fetching` does NOT
    /// prevent the open-meteo fetch nor the prose-dispatch path. The
    /// outcome still carries a real forecast.
    #[tokio::test]
    async fn satellite_404_does_not_block_the_fetch() {
        let (sat_url, sat_calls) = spawn_satellite_404().await;
        let (om_url, om_count) = spawn_open_meteo(canned_today_body()).await;
        let state = build_state(sat_url, &om_url);
        let ctx = OrchestratorContext::with_channel(state, Channel::Voice);
        let cmd = weather_today_command();

        let outcome = dispatch_weather(&ctx, &cmd, IntentVia::Llm)
            .await
            .expect("dispatch_weather must complete despite satellite 404");

        // The satellite was hit (404), open-meteo was hit, and the outcome
        // envelope reports `state: "ok"` carrying real data — not the
        // fetch_failed branch.
        assert_eq!(
            sat_calls.lock().unwrap().clone(),
            vec!["weather_fetching".to_string()]
        );
        assert!(*om_count.lock().unwrap() >= 1);
        assert_eq!(outcome.result["state"], "ok");
        assert!(outcome.result["spoken"].is_string());
    }

    // -----------------------------------------------------------------------
    // Task group 7: per-query location override integration tests.
    // -----------------------------------------------------------------------

    /// Mock geocoder: serves a fixed JSON body and records each request's
    /// query string into the returned Vec.
    async fn spawn_geocoder(body: Value) -> (String, Arc<Mutex<Vec<String>>>) {
        let queries = Arc::new(Mutex::new(Vec::<String>::new()));
        let tracked = queries.clone();
        let body = Arc::new(body);
        let router = Router::new().route(
            "/v1/search",
            get(move |req: axum::http::Request<axum::body::Body>| {
                let body = body.clone();
                let tracked = tracked.clone();
                async move {
                    tracked
                        .lock()
                        .unwrap()
                        .push(req.uri().query().unwrap_or("").to_string());
                    Json((*body).clone())
                }
            }),
        );
        (spawn(router).await, queries)
    }

    /// Mock open-meteo that records each request's query string (rather than
    /// just counting calls). Used by tests that need to assert on lat/lon in
    /// the URL.
    async fn spawn_open_meteo_capturing(body: Value) -> (String, Arc<Mutex<Vec<String>>>) {
        let queries = Arc::new(Mutex::new(Vec::<String>::new()));
        let tracked = queries.clone();
        let body = Arc::new(body);
        let router = Router::new().route(
            "/v1/forecast",
            get(move |req: axum::http::Request<axum::body::Body>| {
                let body = body.clone();
                let tracked = tracked.clone();
                async move {
                    tracked
                        .lock()
                        .unwrap()
                        .push(req.uri().query().unwrap_or("").to_string());
                    Json((*body).clone())
                }
            }),
        );
        (spawn(router).await, queries)
    }

    /// Build a `ServerState` with both `OPEN_METEO_BASE_URL` and
    /// `OPEN_METEO_GEOCODING_BASE_URL` pointing at mock servers. The env
    /// mutex is held for the whole region so concurrent test threads don't
    /// race on the env vars.
    fn build_state_with_geocoder(
        satellite_url: String,
        open_meteo_url: &str,
        geocoder_url: &str,
    ) -> Arc<ServerState> {
        let _guard = env_mutex().lock().unwrap();
        std::env::set_var("OPEN_METEO_BASE_URL", open_meteo_url);
        std::env::set_var("OPEN_METEO_GEOCODING_BASE_URL", geocoder_url);
        let state = ServerState::new(test_config(satellite_url)).unwrap();
        std::env::remove_var("OPEN_METEO_BASE_URL");
        std::env::remove_var("OPEN_METEO_GEOCODING_BASE_URL");
        state
    }

    fn geocode_flims_body() -> Value {
        json!({"results": [
            {"name": "Flims", "country_code": "CH", "latitude": 46.83705, "longitude": 9.28458}
        ]})
    }

    fn geocode_empty_body() -> Value {
        json!({"results": []})
    }

    fn weather_command_with_location(name: &str) -> ResolvedCommand {
        ResolvedCommand {
            playable: ResolvedPlayable::WeatherQuery {
                horizon: "today".to_string(),
                location: Some(name.to_string()),
            },
            heard_text: format!("what's the weather in {name}"),
        }
    }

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
