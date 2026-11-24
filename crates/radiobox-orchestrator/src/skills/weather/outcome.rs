//! Outcome envelopes for the weather skill — the `SkillOutcome` shapes
//! returned for a served forecast and for a geocode failure.

use radiobox_voice::skill::{IntentVia, SkillOutcome};
use serde_json::json;

use crate::weather_client::Horizon;

/// Geocode-failure outcome envelope (§5.5 of the change). The result
/// carries `state = "geocode_failed"` and `location_requested` (the
/// user's verbatim string). `activation_args.location` also carries the
/// verbatim string — there is no canonical to override with on failure,
/// and the spec's routing requirement says `intent.args.location` SHALL
/// be the user-supplied string when `location` is present in the tool
/// call.
///
/// `http_error` is the geocoder's error chain when the lookup failed at
/// the HTTP layer (an outage, not an unknown place); it lands in
/// `result.error`, which marks the activation as a failed turn. A plain
/// "no such place" leaves it `None` and the result has no `error` key.
pub(super) fn geocode_failed_outcome(
    via: IntentVia,
    horizon: Horizon,
    name_requested: &str,
    spoken: &str,
    http_error: Option<&str>,
) -> SkillOutcome {
    let mut result = json!({
        "command": "weather_query",
        "state": "geocode_failed",
        "horizon": horizon.as_str(),
        "location_requested": name_requested,
        "spoken": spoken,
    });
    if let Some(err) = http_error {
        result["error"] = json!(err);
    }
    SkillOutcome {
        reply_text: Some(spoken.to_string()),
        via,
        tool: Some("weather_query".to_string()),
        result,
        confirmation: None,
        activation_args: json!({
            "horizon": horizon.as_str(),
            "location": name_requested,
        }),
        attributed_skill: Some("weather"),
        follow_up: None,
    }
}

pub(super) fn weather_outcome(
    via: IntentVia,
    horizon: Horizon,
    location: &str,
    result: serde_json::Value,
) -> SkillOutcome {
    // The prose (`result.spoken`) is the reply: spoken already on Voice,
    // and sent as text by the WhatsApp fan-out.
    let reply_text = result["spoken"].as_str().map(str::to_string);
    SkillOutcome {
        reply_text,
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
