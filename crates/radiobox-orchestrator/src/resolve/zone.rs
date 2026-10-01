//! Resolver speaker-zone client (`pipewire-airplay-zones`).
//!
//! The resolver owns zone state; the orchestrator queries it (to gate A10 EQ on
//! the kitchen zone, task 7) and sets it (the zone-switch voice skill, task 8).

use crate::config::Config;

use super::errors::{map_resolver_error, ResolverError};
use super::{resolver_base, resolver_request, vm_client};

/// The two content output zones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Kitchen,
    LivingRoom,
}

impl Zone {
    pub fn as_str(self) -> &'static str {
        match self {
            Zone::Kitchen => "kitchen",
            Zone::LivingRoom => "living_room",
        }
    }

    pub fn parse(s: &str) -> Option<Zone> {
        match s {
            "kitchen" => Some(Zone::Kitchen),
            "living_room" => Some(Zone::LivingRoom),
            _ => None,
        }
    }
}

/// Outcome of a zone switch, so the voice skill can speak the right line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetZoneOutcome {
    /// Switched successfully; content is now on this zone.
    Switched(Zone),
    /// The living-room receiver (Onkyo) could not be reached.
    Unreachable,
    /// PipeWire is unavailable (no audio graph to switch within).
    Unavailable,
}

/// GET /output/zone — the zone content is *effectively* on right now.
///
/// Returns `None` when no sink is currently live (the resolver reports
/// `active: false`, e.g. PipeWire unreachable) — callers should treat that as
/// "no living speaker", which for EQ means the kitchen-safe default.
pub async fn get_effective_zone(cfg: &Config) -> Result<Option<Zone>, ResolverError> {
    if cfg.dry_run {
        return Ok(Some(Zone::Kitchen));
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/output/zone", resolver_base(cfg));

    let resp = resolver_request(&client, reqwest::Method::GET, &url)
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(map_resolver_error(status, &body));
    }
    Ok(parse_effective_zone(&body))
}

/// Pure: extract the effective zone from a `GET /output/zone` body. `None` when
/// the resolver reports `active: false`, or the zone is null/unrecognized.
fn parse_effective_zone(body: &str) -> Option<Zone> {
    let parsed: serde_json::Value = serde_json::from_str(body).ok()?;
    if parsed.get("active").and_then(|v| v.as_bool()) == Some(false) {
        return None;
    }
    parsed
        .get("zone")
        .and_then(|v| v.as_str())
        .and_then(Zone::parse)
}

/// POST /output/zone — switch the active content zone. Maps the resolver's
/// 200 / 503-zone_unreachable / 503-pipewire_unavailable responses onto a
/// [`SetZoneOutcome`] the skill can speak.
pub async fn set_zone(cfg: &Config, zone: Zone) -> Result<SetZoneOutcome, ResolverError> {
    if cfg.dry_run {
        return Ok(SetZoneOutcome::Switched(zone));
    }

    let client = vm_client(cfg).map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;
    let url = format!("{}/output/zone", resolver_base(cfg));

    let resp = resolver_request(&client, reqwest::Method::POST, &url)
        .json(&serde_json::json!({ "zone": zone.as_str() }))
        .send()
        .await
        .map_err(|e| ResolverError::ResolverUnreachable(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    match interpret_set_zone(status.is_success(), &body, zone) {
        Some(outcome) => Ok(outcome),
        None => Err(map_resolver_error(status, &body)),
    }
}

/// Pure: map a `POST /output/zone` response to an outcome. `None` means "this
/// is a genuine error, surface it via map_resolver_error" (an unexpected
/// non-2xx); the named failure kinds become speakable outcomes.
fn interpret_set_zone(success: bool, body: &str, requested: Zone) -> Option<SetZoneOutcome> {
    let parsed: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
    if success {
        let z = parsed
            .get("zone")
            .and_then(|v| v.as_str())
            .and_then(Zone::parse)
            .unwrap_or(requested);
        return Some(SetZoneOutcome::Switched(z));
    }
    match parsed
        .get("error")
        .and_then(|e| e.get("kind"))
        .and_then(|k| k.as_str())
        .unwrap_or("")
    {
        "zone_unreachable" => Some(SetZoneOutcome::Unreachable),
        "pipewire_unavailable" => Some(SetZoneOutcome::Unavailable),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_effective_zone_and_active_false() {
        assert_eq!(
            parse_effective_zone(
                r#"{"zone":"living_room","preference":"living_room","active":true}"#
            ),
            Some(Zone::LivingRoom)
        );
        assert_eq!(
            parse_effective_zone(r#"{"zone":"kitchen","preference":"kitchen","active":true}"#),
            Some(Zone::Kitchen)
        );
        // active:false ⇒ no live sink ⇒ None (EQ falls to kitchen-safe default).
        assert_eq!(
            parse_effective_zone(r#"{"zone":null,"preference":"kitchen","active":false}"#),
            None
        );
        assert_eq!(parse_effective_zone("not json"), None);
    }

    #[test]
    fn interprets_set_zone_outcomes() {
        assert_eq!(
            interpret_set_zone(
                true,
                r#"{"ok":true,"zone":"living_room"}"#,
                Zone::LivingRoom
            ),
            Some(SetZoneOutcome::Switched(Zone::LivingRoom))
        );
        assert_eq!(
            interpret_set_zone(
                false,
                r#"{"ok":false,"zone":"kitchen","error":{"kind":"zone_unreachable"}}"#,
                Zone::LivingRoom
            ),
            Some(SetZoneOutcome::Unreachable)
        );
        assert_eq!(
            interpret_set_zone(
                false,
                r#"{"error":{"kind":"pipewire_unavailable"}}"#,
                Zone::LivingRoom
            ),
            Some(SetZoneOutcome::Unavailable)
        );
        // An unexpected non-2xx (e.g. 500) is a genuine error → None (map_resolver_error).
        assert_eq!(
            interpret_set_zone(false, r#"{"error":{"kind":"internal"}}"#, Zone::LivingRoom),
            None
        );
    }
}
