//! Voice adapter for the `SeekRelative` action.
//!
//! Mirrors the shape of `restart.rs` / `back_to_live.rs`: a thin wrapper
//! that calls into `playback_ops::seek_relative` for the provider-aware
//! seek, then maps the structured `SeekRelativeOutcome` into a
//! `SkillOutcome` with a spoken confirmation. The MCP path
//! (`http/playback.rs::dispatch_seek_relative_mcp`) calls the same
//! `playback_ops::seek_relative` — that is the single owner of provider
//! routing.

use radiobox_voice::skill::{
    Confirmation, IntentVia, SkillFailure, SkillFailureKind, SkillOutcome,
};
use radiobox_voice::ResolvedCommand;
use serde_json::{json, Value};

use crate::confirmation::{dispatch_confirmation, speak_error};
use crate::playback_ops::{
    best_effort_title as ops_best_effort_title, seek_relative as ops_seek_relative,
    PlaybackOpsError, SeekRelativeOutcome,
};
use crate::skills::OrchestratorContext;
use crate::spotify::Provider;

use super::seek_resume::resume_after_seek;

/// Voice-path dispatch for `PlaybackAction::SeekRelative { delta_s }`.
///
/// Fires the predicted success phrase ("rewound 5 minutes" / "forward 5
/// minutes") via Piper TTS in parallel with the resolver/Spotify call,
/// so speech masks the round-trip latency. If the actual outcome is an
/// edge case (clamped_end, at_live_edge, swapped_to_live, etc.) the
/// in-flight TTS is surfaced as `result["tts"]` and the corrected
/// phrase is dispatched as the envelope's `Confirmation`.
pub(super) async fn dispatch_seek_relative(
    ctx: &OrchestratorContext,
    resolved: &ResolvedCommand,
    via: IntentVia,
    delta_s: i32,
) -> Result<SkillOutcome, SkillFailure> {
    // §5.4 short-circuit: zero or absurd magnitude skips both the parallel
    // TTS and the playback_ops call — speaking "rewound 0 seconds" in
    // parallel would be a UX smell on the missing-amount refusal.
    if delta_s == 0 || delta_s.abs() > crate::playback_ops::seek_relative::MAX_DELTA_S {
        return Ok(refusal_envelope(
            resolved,
            via,
            json!({
                "action": "seek_relative",
                "status": "missing_amount",
            }),
            "by how much?",
        ));
    }

    let predicted = success_phrase(delta_s);
    let (op_result, tts) = tokio::join!(
        ops_seek_relative(&ctx.state, delta_s),
        dispatch_confirmation(&ctx.state, &predicted),
    );

    match op_result {
        // ── Success outcomes ──────────────────────────────────────────────────
        // The parallel TTS ("rewound 5 minutes" / "forward 5 minutes") already
        // fired and is correct for these outcomes — suppress the deferred
        // Confirmation and surface the TTS diagnostic in `result["tts"]` so
        // the dispatcher knows we already spoke.
        Ok(SeekRelativeOutcome::Seeked {
            provider,
            kind,
            delta_s,
            position_s,
        }) => {
            note_provider(ctx, provider).await;
            Ok(success_envelope_with_parallel_tts(
                resolved, via, provider, kind, delta_s, position_s, "seeked", tts,
            ))
        }

        Ok(SeekRelativeOutcome::ClampedEnd {
            provider,
            kind,
            delta_s,
            position_s,
        }) => {
            note_provider(ctx, provider).await;
            // "at the end of <title>" — corrects the parallel "forward N" with
            // an edge phrase. The parallel TTS already spoke; we deliberately
            // double-speak here so the user hears the more specific outcome.
            let title = ops_best_effort_title(&ctx.state).await;
            let spoken = match title {
                Some(t) => format!("at the end of {t}"),
                None => "at the end".to_string(),
            };
            Ok(success_envelope_with_correction(
                resolved,
                via,
                provider,
                kind,
                delta_s,
                position_s,
                "clamped_end",
                Some(spoken),
                tts,
            ))
        }

        Ok(SeekRelativeOutcome::ClampedBegin {
            provider,
            kind,
            delta_s,
            position_s,
        }) => {
            note_provider(ctx, provider).await;
            // Silent correction — the parallel "rewound N" already spoke and
            // the audible jump to 0 IS the confirmation. No second phrase.
            Ok(success_envelope_with_parallel_tts(
                resolved,
                via,
                provider,
                kind,
                delta_s,
                position_s,
                "clamped_begin",
                tts,
            ))
        }

        Ok(SeekRelativeOutcome::AtLiveEdge { delta_s }) => {
            // Parallel "forward N" spoke; correct with the edge phrase.
            Ok(refusal_envelope_with_correction(
                resolved,
                via,
                json!({
                    "action": "seek_relative",
                    "status": "at_live_edge",
                    "provider": "bbc",
                    "kind": "live",
                    "delta_s": delta_s,
                }),
                "already at the end",
                tts,
            ))
        }

        Ok(SeekRelativeOutcome::SwappedToLive { delta_s }) => {
            // A successful seek (the forward delta crossed the edge onto the
            // master URL); only the spoken phrase is corrected.
            note_provider(ctx, "bbc").await;
            Ok(refusal_envelope_with_correction(
                resolved,
                via,
                json!({
                    "action": "seek_relative",
                    "status": "swapped_to_live",
                    "provider": "bbc",
                    "kind": "live",
                    "delta_s": delta_s,
                }),
                "back at live",
                tts,
            ))
        }

        Ok(SeekRelativeOutcome::RewindOutOfBuffer { delta_s }) => {
            Ok(refusal_envelope_with_correction(
                resolved,
                via,
                json!({
                    "action": "seek_relative",
                    "status": "rewind_out_of_buffer",
                    "provider": "bbc",
                    "kind": "live",
                    "delta_s": delta_s,
                }),
                "can't rewind that far on live radio",
                tts,
            ))
        }

        Ok(SeekRelativeOutcome::NothingPlaying) => Ok(refusal_envelope_with_correction(
            resolved,
            via,
            json!({
                "action": "seek_relative",
                "status": "nothing_playing",
            }),
            "nothing's playing to seek",
            tts,
        )),

        Ok(SeekRelativeOutcome::ResolverUnavailable) => Ok(refusal_envelope_with_correction(
            resolved,
            via,
            json!({
                "action": "seek_relative",
                "status": "resolver_unavailable",
            }),
            "Sorry, I can't reach the player right now.",
            tts,
        )),

        Ok(SeekRelativeOutcome::MissingAmount) => {
            // Defensive: the §5.4 short-circuit above already covered the
            // common case. This arm catches any future MissingAmount that
            // playback_ops returns mid-flight.
            Ok(refusal_envelope_with_correction(
                resolved,
                via,
                json!({
                    "action": "seek_relative",
                    "status": "missing_amount",
                }),
                "by how much?",
                tts,
            ))
        }

        // ── Error outcomes ────────────────────────────────────────────────────
        Err(PlaybackOpsError::SpotifyUnauthorised(reason)) => {
            let mut failure = SkillFailure::new(
                SkillFailureKind::Internal,
                format!("spotify_unauthorised: {reason}"),
            )
            .with_tool("playback_control");
            if let Some(diag) =
                speak_error(&ctx.state, "Sorry, Spotify isn't authorised right now.").await
            {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }

        Err(PlaybackOpsError::SpotifyNoActiveSession) => {
            let mut failure = SkillFailure::new(
                SkillFailureKind::ResolveFailed,
                "spotify_no_active_session: no active playback session".to_string(),
            )
            .with_tool("playback_control");
            if let Some(diag) = speak_error(&ctx.state, "nothing's playing on Spotify").await {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }

        Err(PlaybackOpsError::SpotifyDeviceNotFound(name)) => {
            tracing::warn!(target: "spotify", device = %name, "spotify device disappeared during seek");
            let mut failure = SkillFailure::new(
                SkillFailureKind::ResolveFailed,
                format!("spotify_device_not_found: {name}"),
            )
            .with_tool("playback_control");
            if let Some(diag) = speak_error(
                &ctx.state,
                "Sorry, the Spotify speaker isn't reachable right now.",
            )
            .await
            {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }

        Err(PlaybackOpsError::SpotifyRestartFailed(detail)) => {
            tracing::warn!(target: "spotify", error = %detail, "spotify seek failed");
            let mut failure = SkillFailure::new(
                SkillFailureKind::Internal,
                format!("spotify_restart_failed: {detail}"),
            )
            .with_tool("playback_control");
            if let Some(diag) =
                speak_error(&ctx.state, "Sorry, Spotify isn't reachable right now.").await
            {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }

        Err(PlaybackOpsError::ResolverSeekFailed(detail)) => {
            tracing::warn!(target: "playback_control", error = %detail, "resolver seek failed during seek_relative");
            let mut failure = SkillFailure::new(
                SkillFailureKind::Internal,
                format!("resolver_seek_failed: {detail}"),
            )
            .with_tool("playback_control");
            if let Some(diag) = speak_error(&ctx.state, "Sorry, I couldn't seek right now.").await {
                if let Ok(value) = serde_json::to_value(&diag) {
                    failure = failure.with_existing_error_tts(value);
                }
            }
            Err(failure.silent())
        }

        Err(
            err @ (PlaybackOpsError::SpotifySkipFailed(_)
            | PlaybackOpsError::ResolverVolumeFailed(_)),
        ) => {
            unreachable!("seek_relative cannot produce {err:?}")
        }
    }
}

/// A successful seek ends playing (row H): `resume_after_seek` records the
/// provider as playing and resumes it.
async fn note_provider(ctx: &OrchestratorContext, provider: &str) {
    let p = match provider {
        "spotify" => Provider::Spotify,
        _ => Provider::Bbc,
    };
    resume_after_seek(ctx, p).await;
}

/// Success envelope where the parallel TTS already spoke the right phrase.
/// Surfaces the TTS diagnostic in `result["tts"]` and suppresses the
/// deferred Confirmation (no double-speech).
#[allow(clippy::too_many_arguments)]
fn success_envelope_with_parallel_tts(
    resolved: &ResolvedCommand,
    via: IntentVia,
    provider: &str,
    kind: &str,
    delta_s: i32,
    position_s: Option<i64>,
    status: &str,
    tts: Option<crate::tts::TtsDiagnostic>,
) -> SkillOutcome {
    let mut result = json!({
        "action": "seek_relative",
        "provider": provider,
        "kind": kind,
        "delta_s": delta_s,
        "status": status,
    });
    if let Some(p) = position_s {
        result["position_s"] = Value::from(p);
    }
    if let Some(tts) = tts {
        if let Ok(value) = serde_json::to_value(tts) {
            result["tts"] = value;
        }
    }
    SkillOutcome {
        reply_text: None,
        via,
        tool: Some("playback_control".to_string()),
        result,
        confirmation: None,
        activation_args: crate::skills::shared::activation_args_for(resolved),
        attributed_skill: Some("playback-control"),
        follow_up: None,
    }
}

/// Success envelope where the parallel TTS spoke the predicted phrase but
/// the outcome is an edge case — surface the parallel TTS AND emit a
/// corrective Confirmation. User hears "forward 5 minutes" + "at the end".
#[allow(clippy::too_many_arguments)]
fn success_envelope_with_correction(
    resolved: &ResolvedCommand,
    via: IntentVia,
    provider: &str,
    kind: &str,
    delta_s: i32,
    position_s: Option<i64>,
    status: &str,
    correction: Option<String>,
    tts: Option<crate::tts::TtsDiagnostic>,
) -> SkillOutcome {
    let mut result = json!({
        "action": "seek_relative",
        "provider": provider,
        "kind": kind,
        "delta_s": delta_s,
        "status": status,
    });
    if let Some(p) = position_s {
        result["position_s"] = Value::from(p);
    }
    if let Some(tts) = tts {
        if let Ok(value) = serde_json::to_value(tts) {
            result["tts"] = value;
        }
    }
    SkillOutcome {
        reply_text: None,
        via,
        tool: Some("playback_control".to_string()),
        result,
        confirmation: correction.map(Confirmation::text),
        activation_args: crate::skills::shared::activation_args_for(resolved),
        attributed_skill: Some("playback-control"),
        follow_up: None,
    }
}

/// Refusal envelope without parallel TTS — used by the §5.4 short-circuit
/// arm where we skipped the `tokio::join!` to avoid speaking "rewound 0".
fn refusal_envelope(
    resolved: &ResolvedCommand,
    via: IntentVia,
    result: Value,
    spoken: &str,
) -> SkillOutcome {
    SkillOutcome {
        reply_text: None,
        via,
        tool: Some("playback_control".to_string()),
        result,
        confirmation: Some(Confirmation::text(spoken.to_string())),
        activation_args: crate::skills::shared::activation_args_for(resolved),
        attributed_skill: Some("playback-control"),
        follow_up: None,
    }
}

/// Refusal envelope where the parallel TTS already spoke the predicted
/// success phrase but the outcome turned out to be a refusal — surface
/// the parallel TTS in `result["tts"]` AND emit the corrective
/// Confirmation.
fn refusal_envelope_with_correction(
    resolved: &ResolvedCommand,
    via: IntentVia,
    mut result: Value,
    correction: &str,
    tts: Option<crate::tts::TtsDiagnostic>,
) -> SkillOutcome {
    if let Some(tts) = tts {
        if let Ok(value) = serde_json::to_value(tts) {
            result["tts"] = value;
        }
    }
    SkillOutcome {
        reply_text: None,
        via,
        tool: Some("playback_control".to_string()),
        result,
        confirmation: Some(Confirmation::text(correction.to_string())),
        activation_args: crate::skills::shared::activation_args_for(resolved),
        attributed_skill: Some("playback-control"),
        follow_up: None,
    }
}

/// Render |delta_s| as a natural-language duration in the largest natural
/// granularity (design.md D7). Examples:
/// - 30   → "30 seconds"
/// - 60   → "1 minute"
/// - 90   → "90 seconds"            (NOT "1 minute 30 seconds" — minutes don't divide cleanly)
/// - 300  → "5 minutes"
/// - 3600 → "1 hour"
/// - 5400 → "1 hour 30 minutes"
///
/// Rule: hours render whenever `secs % 3600 == 0`; if the remainder is a
/// multiple of 60 we add "<m> minutes" (so 5400 → "1 hour 30 minutes",
/// 3690 → "1 hour 1 minute 30 seconds" if we ever cared — but we don't,
/// `parse_duration` doesn't emit those, so we keep the rule simple).
/// Sub-hour spans that aren't a clean number of minutes always render in
/// seconds — that matches the spec's "90s → '90 seconds'" rule.
fn natural_duration(secs: u32) -> String {
    if secs == 0 {
        return "0 seconds".to_string();
    }
    let h = secs / 3600;
    let remainder_after_hours = secs % 3600;
    let m = remainder_after_hours / 60;
    let s_after_minutes = remainder_after_hours % 60;

    if h > 0 {
        let hour_word = if h == 1 { "hour" } else { "hours" };
        if remainder_after_hours == 0 {
            return format!("{h} {hour_word}");
        }
        if s_after_minutes == 0 {
            let minute_word = if m == 1 { "minute" } else { "minutes" };
            return format!("{h} {hour_word} {m} {minute_word}");
        }
        // Hours plus a non-minute-aligned remainder — render the remainder in seconds.
        let sec_word = if remainder_after_hours == 1 {
            "second"
        } else {
            "seconds"
        };
        return format!("{h} {hour_word} {remainder_after_hours} {sec_word}");
    }

    // No hours. Use minutes only if `secs` divides cleanly into minutes —
    // otherwise render in seconds.
    if s_after_minutes == 0 && m > 0 {
        let minute_word = if m == 1 { "minute" } else { "minutes" };
        return format!("{m} {minute_word}");
    }
    let sec_word = if secs == 1 { "second" } else { "seconds" };
    format!("{secs} {sec_word}")
}

fn success_phrase(delta_s: i32) -> String {
    let amount = natural_duration(delta_s.unsigned_abs());
    if delta_s < 0 {
        format!("rewound {amount}")
    } else {
        format!("forward {amount}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mirrors the examples in `design.md` D7. Pin the spec rule so a
    /// future regression in `natural_duration` trips this test instead of
    /// being heard live.
    #[test]
    fn natural_duration_renders_examples_from_spec() {
        assert_eq!(natural_duration(30), "30 seconds");
        assert_eq!(natural_duration(60), "1 minute");
        assert_eq!(natural_duration(90), "90 seconds");
        assert_eq!(natural_duration(300), "5 minutes");
        assert_eq!(natural_duration(3600), "1 hour");
        assert_eq!(natural_duration(5400), "1 hour 30 minutes");
        // Anchor a few additional invariants implied by the rule.
        assert_eq!(natural_duration(1), "1 second");
        assert_eq!(natural_duration(120), "2 minutes");
        assert_eq!(natural_duration(7200), "2 hours");
    }

    #[test]
    fn success_phrase_picks_verb_from_sign() {
        assert_eq!(success_phrase(-300), "rewound 5 minutes");
        assert_eq!(success_phrase(300), "forward 5 minutes");
        assert_eq!(success_phrase(-3600), "rewound 1 hour");
        assert_eq!(success_phrase(-90), "rewound 90 seconds");
    }
}
