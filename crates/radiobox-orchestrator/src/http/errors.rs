use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use radiobox_voice::VoiceError;
use serde_json::Value;

use crate::confirmation::speak_error;
use crate::server::ServerState;
use crate::tts::{TtsAttempts, TtsDiagnostic};

use super::{Envelope, ErrorBody};

#[derive(Debug)]
pub enum AppError {
    Validation {
        tool: Option<String>,
        message: String,
    },
    UnknownEntity {
        tool: String,
        message: String,
    },
    ResolverUnreachable {
        tool: Option<String>,
        message: String,
    },
    /// The resolver is reachable and working, but its VPN exit is not
    /// UK-eligible, so UK-only content (on-demand) cannot be served.
    ///
    /// Deliberately a separate variant from `ResolverUnreachable` even though
    /// it is IDENTICAL on the wire — same `kind()`, same `status()`. The split
    /// exists purely so the listener hears what degraded mode can still do
    /// instead of a generic failure (`.scratch/bbc-vpn-uk-exit-blocked/03`,
    /// decision 3).
    ///
    /// Note the asymmetry this creates in the `SkillFailure` round trip below:
    /// `GeoBlocked` converts to `K::ResolverUnreachable` and comes back as
    /// `ResolverUnreachable`. That is safe *because* the spoken phrase is
    /// resolved before the conversion (see `skills/bbc.rs`, which calls
    /// `spoken_error_message` on the `AppError` and only then converts), and
    /// because every wire-visible property survives unchanged.
    GeoBlocked {
        tool: Option<String>,
        message: String,
    },
    OllamaUnreachable {
        tool: Option<String>,
        message: String,
    },
    ResolveFailed {
        tool: Option<String>,
        message: String,
    },
    PlaybackFailed {
        tool: Option<String>,
        message: String,
    },
    Internal {
        tool: Option<String>,
        message: String,
    },
    WhatsAppUnreachable {
        tool: Option<String>,
        message: String,
        /// The host `unpaired` sentinel was present when the failure was
        /// built (whatsapp-bridge-stability/03): speak the re-pair notice.
        /// Same wire kind / status either way.
        unpaired: bool,
        /// The bridge's `/api/health` reported `reason=client_outdated` when
        /// the failure was built (whatsapp-bridge-stability/06): speak the
        /// software-update notice. `unpaired` wins when both are set.
        outdated: bool,
    },
    WhatsAppSendFailed {
        tool: Option<String>,
        message: String,
    },
    SpotifyUnauthorised {
        tool: Option<String>,
        message: String,
    },
    SpotifyUnreachable {
        tool: Option<String>,
        message: String,
    },
    SpotifyPlayFailed {
        tool: Option<String>,
        message: String,
    },
}

impl AppError {
    pub(super) fn validation(tool: impl Into<Option<String>>, message: impl Into<String>) -> Self {
        Self::Validation {
            tool: tool.into(),
            message: message.into(),
        }
    }

    pub(crate) fn kind(&self) -> &'static str {
        match self {
            AppError::Validation { .. } => "validation",
            AppError::UnknownEntity { .. } => "unknown_entity",
            // Same wire kind as ResolverUnreachable on purpose — see GeoBlocked.
            AppError::ResolverUnreachable { .. } | AppError::GeoBlocked { .. } => {
                "resolver_unreachable"
            }
            AppError::OllamaUnreachable { .. } => "ollama_unreachable",
            AppError::ResolveFailed { .. } => "resolve_failed",
            AppError::PlaybackFailed { .. } => "playback_failed",
            AppError::Internal { .. } => "internal",
            AppError::WhatsAppUnreachable { .. } => "whatsapp_unreachable",
            AppError::WhatsAppSendFailed { .. } => "whatsapp_send_failed",
            AppError::SpotifyUnauthorised { .. } => "spotify_unauthorised",
            AppError::SpotifyUnreachable { .. } => "spotify_unreachable",
            AppError::SpotifyPlayFailed { .. } => "spotify_play_failed",
        }
    }

    pub(super) fn message(&self) -> &str {
        match self {
            AppError::Validation { message, .. }
            | AppError::UnknownEntity { message, .. }
            | AppError::ResolverUnreachable { message, .. }
            | AppError::GeoBlocked { message, .. }
            | AppError::OllamaUnreachable { message, .. }
            | AppError::ResolveFailed { message, .. }
            | AppError::PlaybackFailed { message, .. }
            | AppError::Internal { message, .. }
            | AppError::WhatsAppUnreachable { message, .. }
            | AppError::WhatsAppSendFailed { message, .. }
            | AppError::SpotifyUnauthorised { message, .. }
            | AppError::SpotifyUnreachable { message, .. }
            | AppError::SpotifyPlayFailed { message, .. } => message,
        }
    }

    pub(super) fn tool(&self) -> Option<String> {
        match self {
            AppError::Validation { tool, .. }
            | AppError::ResolverUnreachable { tool, .. }
            | AppError::GeoBlocked { tool, .. }
            | AppError::OllamaUnreachable { tool, .. }
            | AppError::ResolveFailed { tool, .. }
            | AppError::PlaybackFailed { tool, .. }
            | AppError::Internal { tool, .. }
            | AppError::WhatsAppUnreachable { tool, .. }
            | AppError::WhatsAppSendFailed { tool, .. }
            | AppError::SpotifyUnauthorised { tool, .. }
            | AppError::SpotifyUnreachable { tool, .. }
            | AppError::SpotifyPlayFailed { tool, .. } => tool.clone(),
            AppError::UnknownEntity { tool, .. } => Some(tool.clone()),
        }
    }

    pub(super) fn status(&self) -> StatusCode {
        match self {
            AppError::Validation { .. } => StatusCode::BAD_REQUEST,
            AppError::UnknownEntity { .. } => StatusCode::NOT_FOUND,
            AppError::ResolverUnreachable { .. }
            | AppError::GeoBlocked { .. }
            | AppError::OllamaUnreachable { .. }
            | AppError::WhatsAppUnreachable { .. }
            | AppError::SpotifyUnauthorised { .. }
            | AppError::SpotifyUnreachable { .. } => StatusCode::SERVICE_UNAVAILABLE,
            AppError::ResolveFailed { .. }
            | AppError::PlaybackFailed { .. }
            | AppError::WhatsAppSendFailed { .. }
            | AppError::SpotifyPlayFailed { .. } => StatusCode::BAD_GATEWAY,
            AppError::Internal { .. } => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = self.status();
        let body = Envelope::<Value> {
            ok: false,
            tool: self.tool(),
            result: None,
            error: Some(ErrorBody {
                kind: self.kind().to_string(),
                message: self.message().to_string(),
            }),
        };
        (status, Json(body)).into_response()
    }
}

/// Map an `AppError` to the protocol-side `SkillFailure`. The reverse
/// (`skill_failure_to_app_error`) reconstructs the same variant from the
/// skill failure so the HTTP error mapping is exactly the same.
pub fn app_error_to_skill_failure(err: AppError) -> radiobox_voice::SkillFailure {
    use radiobox_voice::SkillFailureKind as K;
    let kind = match &err {
        AppError::Validation { .. } => K::Validation,
        AppError::UnknownEntity { .. } => K::UnknownEntity,
        // GeoBlocked collapses to ResolverUnreachable here; the spoken phrase
        // has already been chosen by this point. See the variant's doc comment.
        AppError::ResolverUnreachable { .. } | AppError::GeoBlocked { .. } => {
            K::ResolverUnreachable
        }
        AppError::OllamaUnreachable { .. } => K::OllamaUnreachable,
        AppError::ResolveFailed { .. } => K::ResolveFailed,
        AppError::PlaybackFailed { .. } => K::PlaybackFailed,
        AppError::Internal { .. } => K::Internal,
        AppError::WhatsAppUnreachable { unpaired: true, .. } => K::WhatsAppUnpaired,
        AppError::WhatsAppUnreachable { outdated: true, .. } => K::WhatsAppOutdated,
        AppError::WhatsAppUnreachable { .. } => K::WhatsAppUnreachable,
        AppError::WhatsAppSendFailed { .. } => K::WhatsAppSendFailed,
        AppError::SpotifyUnauthorised { .. } => K::SpotifyUnauthorised,
        AppError::SpotifyUnreachable { .. } => K::SpotifyUnreachable,
        AppError::SpotifyPlayFailed { .. } => K::SpotifyPlayFailed,
    };
    radiobox_voice::SkillFailure {
        kind,
        tool: err.tool(),
        message: err.message().to_string(),
        speak_error_on_failure: true,
        confirmation_tts: None,
        existing_error_tts: None,
    }
}

pub fn skill_failure_to_app_error(f: radiobox_voice::SkillFailure) -> AppError {
    use radiobox_voice::SkillFailureKind as K;
    let tool = f.tool;
    let message = f.message;
    match f.kind {
        K::Validation => AppError::Validation { tool, message },
        K::UnknownEntity => AppError::UnknownEntity {
            tool: tool.unwrap_or_default(),
            message,
        },
        K::ResolverUnreachable => AppError::ResolverUnreachable { tool, message },
        K::OllamaUnreachable => AppError::OllamaUnreachable { tool, message },
        K::ResolveFailed => AppError::ResolveFailed { tool, message },
        K::PlaybackFailed => AppError::PlaybackFailed { tool, message },
        K::Internal => AppError::Internal { tool, message },
        K::WhatsAppUnreachable => AppError::WhatsAppUnreachable {
            tool,
            message,
            unpaired: false,
            outdated: false,
        },
        K::WhatsAppUnpaired => AppError::WhatsAppUnreachable {
            tool,
            message,
            unpaired: true,
            outdated: false,
        },
        K::WhatsAppOutdated => AppError::WhatsAppUnreachable {
            tool,
            message,
            unpaired: false,
            outdated: true,
        },
        K::WhatsAppSendFailed => AppError::WhatsAppSendFailed { tool, message },
        K::SpotifyUnauthorised => AppError::SpotifyUnauthorised { tool, message },
        K::SpotifyUnreachable => AppError::SpotifyUnreachable { tool, message },
        K::SpotifyPlayFailed => AppError::SpotifyPlayFailed { tool, message },
    }
}

/// Decode the optional TTS diagnostic slots a skill may have attached to
/// its failure. Skills serialize `TtsDiagnostic` to a `serde_json::Value`
/// because the type lives in this crate; we round-trip it back here.
pub fn take_skill_failure_tts_diagnostics(
    failure: &radiobox_voice::SkillFailure,
) -> (Option<TtsDiagnostic>, Option<TtsDiagnostic>) {
    let confirmation = failure
        .confirmation_tts
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    let error = failure
        .existing_error_tts
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    (confirmation, error)
}

/// Build an error response for voice-command failures.
///
/// Always attempts a safe spoken error message when TTS is enabled, even if
/// `confirmation_tts` indicates an earlier confirmation attempt already occurred.
/// This replaces the old behaviour where a prior confirmation diagnostic
/// suppressed the error utterance entirely.
///
/// When both confirmation and error speech are present, the response includes
/// an additive `tts_attempts` diagnostic while keeping `result.tts` as the
/// final TTS attempt for backward compatibility.
pub(super) async fn voice_error_response(
    state: &Arc<ServerState>,
    error: AppError,
    confirmation_tts: Option<TtsDiagnostic>,
    existing_error_tts: Option<TtsDiagnostic>,
) -> Response {
    voice_error_response_with_policy(state, error, confirmation_tts, existing_error_tts, true).await
}

pub async fn voice_error_response_with_policy(
    state: &Arc<ServerState>,
    error: AppError,
    confirmation_tts: Option<TtsDiagnostic>,
    existing_error_tts: Option<TtsDiagnostic>,
    should_speak_error_tts: bool,
) -> Response {
    let error_tts = match existing_error_tts {
        Some(tts) => Some(tts),
        None if should_speak_error_tts => speak_error(state, spoken_error_message(&error)).await,
        None => None,
    };

    let has_both = confirmation_tts.is_some() && error_tts.is_some();
    let result = if confirmation_tts.is_some() || error_tts.is_some() {
        let mut map = serde_json::Map::new();

        // Always include tts as the last-attempt diagnostic for backward compatibility
        if let Some(ref tts) = error_tts {
            map.insert(
                "tts".to_string(),
                serde_json::to_value(tts).expect("tts diagnostic should serialize"),
            );
        } else if let Some(ref tts) = confirmation_tts {
            map.insert(
                "tts".to_string(),
                serde_json::to_value(tts).expect("tts diagnostic should serialize"),
            );
        }

        // Add tts_attempts when both confirmation and error speech occurred
        if has_both {
            let attempts = TtsAttempts {
                confirmation: confirmation_tts,
                error: error_tts,
            };
            map.insert(
                "tts_attempts".to_string(),
                serde_json::to_value(attempts).expect("tts_attempts should serialize"),
            );
        }

        Some(Value::Object(map))
    } else {
        None
    };

    let status = error.status();
    let body = Envelope::<Value> {
        ok: false,
        tool: error.tool(),
        result,
        error: Some(ErrorBody {
            kind: error.kind().to_string(),
            message: error.message().to_string(),
        }),
    };
    (status, Json(body)).into_response()
}

pub fn spoken_error_message(error: &AppError) -> &'static str {
    let is_shopping_list = matches!(error.tool().as_deref(), Some("add_to_shopping_list"));
    match error {
        AppError::Validation { .. } if is_shopping_list => "I didn't catch what to add.",
        AppError::Validation { .. } => "Sorry, I could not use that request.",
        AppError::UnknownEntity { .. } => "Sorry, I could not find that BBC audio.",
        AppError::ResolverUnreachable { .. } => "Sorry, I cannot reach playback right now.",
        // Names live radio AND podcasts because both demonstrably work from a
        // non-UK exit — verified on the Fusion VM 2026-08-08 with the UK gate
        // broken: `play_audio "The Archers"` played a real episode via tier1,
        // as did a less-common series. A named programme resolves through the
        // local catalog to a tier1 RSS candidate, which returns before the VPN
        // gate in cascade.ts; only a catalog MISS falls through to
        // `audio_search`, and that is the case this phrase answers.
        AppError::GeoBlocked { .. } => {
            "Sorry, the UK connection is down, so I can only play live radio and podcasts."
        }
        AppError::OllamaUnreachable { .. } => "Sorry, I cannot understand speech right now.",
        AppError::ResolveFailed { .. } => "Sorry, I could not resolve that BBC audio.",
        AppError::PlaybackFailed { .. } => "Sorry, I could not control playback.",
        AppError::Internal { .. } => "Sorry, something went wrong.",
        AppError::WhatsAppUnreachable { unpaired: true, .. } => {
            "WhatsApp is logged out and needs re-pairing."
        }
        AppError::WhatsAppUnreachable { outdated: true, .. } => {
            "WhatsApp needs a software update before I can send messages."
        }
        AppError::WhatsAppUnreachable { .. } => "I couldn't reach WhatsApp, please try again.",
        AppError::WhatsAppSendFailed { .. } => "WhatsApp didn't accept that, please try again.",
        // Same text as the Spotify skill's own spoken errors (which speak
        // before converting, so these are a fallback only).
        AppError::SpotifyUnauthorised { .. } => "Sorry, Spotify isn't authorised right now.",
        AppError::SpotifyUnreachable { .. } | AppError::SpotifyPlayFailed { .. } => {
            "Sorry, Spotify isn't reachable right now."
        }
    }
}

pub(super) fn map_voice_error(err: anyhow::Error, tool: Option<String>) -> AppError {
    if let Some(voice_error) = err.downcast_ref::<VoiceError>() {
        return match voice_error {
            VoiceError::OllamaUnreachable { .. } => AppError::OllamaUnreachable {
                tool,
                message: voice_error.to_string(),
            },
            VoiceError::UnresolvedEntity {
                tool: voice_tool, ..
            } => AppError::UnknownEntity {
                tool: tool.unwrap_or_else(|| voice_tool.to_string()),
                message: voice_error.to_string(),
            },
            _ => AppError::Internal {
                tool,
                message: voice_error.to_string(),
            },
        };
    }

    AppError::Internal {
        tool,
        message: err.to_string(),
    }
}

pub fn map_resolve_error(tool: &str, error: crate::resolve::ResolverError) -> AppError {
    use crate::resolve::ResolverError;
    match error {
        ResolverError::UnknownEntity(message) => AppError::UnknownEntity {
            tool: tool.to_string(),
            message,
        },
        // VpnUnavailable is split out from the other two: the resolver is fine,
        // the geography isn't, and degraded mode can still serve live radio and
        // podcasts — so the listener gets told that rather than a flat failure.
        ResolverError::VpnUnavailable(message) => AppError::GeoBlocked {
            tool: Some(tool.to_string()),
            message,
        },
        ResolverError::ResolverUnreachable(message)
        | ResolverError::BrowserUnavailable(message) => AppError::ResolverUnreachable {
            tool: Some(tool.to_string()),
            message,
        },
        ResolverError::TierExhausted { message, tried } => AppError::ResolveFailed {
            tool: Some(tool.to_string()),
            message: if tried.is_empty() {
                message
            } else {
                format!("{message} (tried: {})", tried.join(", "))
            },
        },
        ResolverError::UpstreamBad(message) => AppError::ResolveFailed {
            tool: Some(tool.to_string()),
            message,
        },
        ResolverError::Validation(message) => AppError::Validation {
            tool: Some(tool.to_string()),
            message,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolve::ResolverError;

    // .scratch/bbc-vpn-uk-exit-blocked/03, decision 3: degraded mode is silent
    // on a successful turn and speaks ONLY when the user asks for something it
    // cannot serve. On-demand is that case, so a geo-block needs its own phrase
    // rather than the generic "cannot reach playback".
    #[test]
    fn geo_blocked_speaks_a_degraded_mode_phrase_not_the_generic_one() {
        let geo = AppError::GeoBlocked {
            tool: Some("play_audio".to_string()),
            message: "Resolver VPN is not connected to a UK endpoint".to_string(),
        };
        let generic = AppError::ResolverUnreachable {
            tool: Some("play_audio".to_string()),
            message: "connection refused".to_string(),
        };

        let spoken = spoken_error_message(&geo);
        assert_ne!(spoken, spoken_error_message(&generic));
        // It must tell the listener what they CAN have, not just that it failed.
        assert!(
            spoken.to_lowercase().contains("live radio"),
            "geo-blocked phrase should name what still works, got: {spoken}"
        );
    }

    // The phrase must name BOTH things that survive a non-UK exit, because it
    // is the listener's only guidance about what to ask for next. Measured on
    // the Fusion VM 2026-08-08 with the UK gate broken: live radio played off
    // the WW feed, and `play_audio` played real podcast episodes via tier1 RSS
    // (a named programme resolves through the local catalog to a tier1
    // candidate, which returns before the VPN gate in cascade.ts).
    //
    // Dropping either word would under-sell degraded mode and push the listener
    // toward the one thing that genuinely cannot be served — an on-demand
    // programme the catalog does not know, which is what raised this error.
    #[test]
    fn geo_blocked_phrase_names_both_things_degraded_mode_can_still_serve() {
        let spoken = spoken_error_message(&AppError::GeoBlocked {
            tool: Some("play_audio".to_string()),
            message: "Resolver VPN is not connected to a UK endpoint".to_string(),
        })
        .to_lowercase();

        assert!(
            spoken.contains("live radio"),
            "phrase must name live radio, which plays off the WW feed: {spoken}"
        );
        assert!(
            spoken.contains("podcast"),
            "phrase must name podcasts, which resolve via catalog + tier1 RSS \
             with no UK IP: {spoken}"
        );
    }

    // The envelope kind and status are the wire contract with the satellite and
    // are asserted by mcp_resolver_contract.rs. GeoBlocked is a presentation
    // split only — it must stay indistinguishable on the wire.
    #[test]
    fn geo_blocked_keeps_the_resolver_unreachable_wire_contract() {
        let geo = AppError::GeoBlocked {
            tool: Some("play_audio".to_string()),
            message: "VPN down".to_string(),
        };
        assert_eq!(geo.kind(), "resolver_unreachable");
        assert_eq!(geo.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(geo.message(), "VPN down");
        assert_eq!(geo.tool().as_deref(), Some("play_audio"));
    }

    #[test]
    fn vpn_unavailable_maps_to_geo_blocked() {
        let mapped = map_resolve_error(
            "play_audio",
            ResolverError::VpnUnavailable("not a UK endpoint".to_string()),
        );
        assert!(
            matches!(mapped, AppError::GeoBlocked { .. }),
            "vpn_unavailable should map to GeoBlocked so it gets its own spoken phrase"
        );
    }

    // browser_unavailable is a genuinely different fault (the browser is down,
    // not the geography) and must keep the generic phrase.
    #[test]
    fn browser_unavailable_still_maps_to_resolver_unreachable() {
        let mapped = map_resolve_error(
            "play_audio",
            ResolverError::BrowserUnavailable("browser down".to_string()),
        );
        assert!(matches!(mapped, AppError::ResolverUnreachable { .. }));
    }

    fn wa_unreachable(unpaired: bool, outdated: bool) -> AppError {
        AppError::WhatsAppUnreachable {
            tool: Some("add_to_shopping_list".to_string()),
            message: "bridge POST /api/send returned HTTP 500 Internal Server Error: \
                      {\"success\":false,\"message\":\"Not connected to WhatsApp\"}"
                .to_string(),
            unpaired,
            outdated,
        }
    }

    // whatsapp-bridge-stability/06 unit 2 (decision 2026-11-11, Maz).
    #[test]
    fn whatsapp_outdated_speaks_software_update_without_try_again() {
        let spoken = spoken_error_message(&wa_unreachable(false, true));
        assert_eq!(
            spoken,
            "WhatsApp needs a software update before I can send messages."
        );
        assert!(!spoken.contains("try again"));
    }

    #[test]
    fn whatsapp_unpaired_and_down_wording_pinned() {
        assert_eq!(
            spoken_error_message(&wa_unreachable(true, false)),
            "WhatsApp is logged out and needs re-pairing."
        );
        assert_eq!(
            spoken_error_message(&wa_unreachable(false, false)),
            "I couldn't reach WhatsApp, please try again."
        );
    }

    #[test]
    fn whatsapp_outdated_survives_skill_failure_round_trip() {
        let back =
            skill_failure_to_app_error(app_error_to_skill_failure(wa_unreachable(false, true)));
        assert_eq!(
            spoken_error_message(&back),
            "WhatsApp needs a software update before I can send messages."
        );
        assert_eq!(back.kind(), "whatsapp_unreachable");
    }
}

pub fn map_resolver_error_for_skill(tool: &str, message: String) -> radiobox_voice::SkillFailure {
    let err = map_resolver_error(Some(tool.to_string()), message);
    app_error_to_skill_failure(err)
}

pub fn map_resolver_error(tool: Option<String>, message: String) -> AppError {
    if looks_unreachable(&message) {
        return AppError::ResolverUnreachable { tool, message };
    }
    AppError::ResolveFailed { tool, message }
}

fn looks_unreachable(message: &str) -> bool {
    [
        "Connection refused",
        "dns error",
        "tcp connect error",
        "operation timed out",
        "error sending request",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}
