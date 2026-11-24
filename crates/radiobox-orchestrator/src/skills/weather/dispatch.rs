//! Request dispatch for the weather skill: horizon parsing, the
//! per-query location override, the open-meteo fetch (with the
//! late-evening refetch), Gemma prose composition and the channel-gated
//! speak.

use std::time::Duration;

use radiobox_voice::skill::{IntentVia, SkillFailure, SkillOutcome};
use radiobox_voice::{ollama, ResolvedCommand, ResolvedPlayable};
use serde_json::json;
use tracing::warn;

use super::super::{Channel, OrchestratorContext};
use super::clock::current_local_hour_minute;
use super::format::{error_template, template_summary};
use super::outcome::{geocode_failed_outcome, weather_outcome};
use super::payload::{build_prose_user_content, pick_served_horizon};
use super::prompts::{
    WEATHER_PROSE_SYSTEM_TODAY, WEATHER_PROSE_SYSTEM_TOMORROW, WEATHER_PROSE_SYSTEM_WEEK,
};
use crate::confirmation::dispatch_confirmation;
use crate::weather_client::{GeocodeError, GeocodeHit, Horizon};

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

pub(in crate::skills) async fn dispatch_weather(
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
                return Ok(geocode_failed_outcome(
                    via,
                    requested_horizon,
                    name,
                    &prose,
                    None,
                ));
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
                return Ok(geocode_failed_outcome(
                    via,
                    requested_horizon,
                    name,
                    &prose,
                    Some(&err_chain),
                ));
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
        // extra round-trip (~1 s on the happy path, ~6.3 s on retry; an
        // out-of-domain location is memoised by the client, so this
        // refetch skips the doomed pinned request).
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_horizon_maps_wire_values() {
        assert_eq!(parse_horizon("today"), Horizon::Today);
        assert_eq!(parse_horizon("tomorrow"), Horizon::Tomorrow);
        assert_eq!(parse_horizon("this_week"), Horizon::ThisWeek);
        // Defensive default — voice schema enum constrains the input, but
        // an unrecognised value must not panic.
        assert_eq!(parse_horizon("next_year"), Horizon::Today);
    }
}
