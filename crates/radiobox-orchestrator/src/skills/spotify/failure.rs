//! Spoken-failure mapping for the Spotify skill: `SpotifyError` →
//! `SkillFailure` (silent, with the spoken error already emitted) and the
//! spoken-message constants.
//!
//! The Ollama error classifier that used to live here was byte-identical to
//! the four other copies; it is now `skills::scoped_extract::classify_voice_error`.
//!
//! Extracted verbatim from the pre-split `skills/spotify.rs`.

use radiobox_voice::skill::{SkillFailure, SkillFailureKind};
use tracing::warn;

use super::OrchestratorContext;
use crate::confirmation::speak_error;
use crate::spotify::SpotifyError;

/// Log the failure and hand back its `diagnostic` label in one step.
///
/// The two are deliberately fused. Logging used to be a per-arm convention and
/// two arms quietly didn't follow it (2026-07-31), so a real outage left no
/// journal line at all. A standalone `log_spotify_failure(&err, query)` call at
/// the top of [`map_spotify_error_ctx`] would fix that but stay trivially
/// deletable — and every unit test below would still pass, because they call
/// the logger directly. Routing every arm's diagnostic through here means
/// removing the log means removing the label the arm needs, which does not
/// compile. The seam is held by the type system rather than by discipline.
pub(super) fn report_failure(err: &SpotifyError, query: &str) -> &'static str {
    log_spotify_failure(err, query);
    failure_diagnostic(err)
}

/// The `diagnostic` label for a failure — the grep handle that reaches the
/// journal, Loki and the span archive.
///
/// Single source for the logged line and for every arm that returns a silent
/// spoken failure. `Validation` is the one exception: its `SkillFailure`
/// carries the validation message itself rather than this label, because that
/// text is user-facing. Its log line still uses the label.
pub(super) fn failure_diagnostic(err: &SpotifyError) -> &'static str {
    match err {
        SpotifyError::Degraded { .. } => "spotify_unauthorised",
        SpotifyError::NoResults { .. } => "spotify_no_results",
        SpotifyError::DeviceNotFound { .. } => "spotify_device_not_found",
        SpotifyError::Unreachable(_) => "spotify_unreachable",
        SpotifyError::TransferFailed { .. } => "spotify_unreachable",
        SpotifyError::PlayFailed { .. } => "spotify_play_failed",
        SpotifyError::Rejected { .. } => "spotify_play_failed",
        SpotifyError::Validation(_) => "spotify_validation",
        SpotifyError::NoActiveSession => "spotify_no_active_session",
    }
}

/// Emit the journal line for a Spotify failure.
///
/// Split out of [`map_spotify_error_ctx`] (which needs an
/// `OrchestratorContext` and so cannot be unit-tested) so that "no
/// user-facing failure is silent in the journal" is a testable rule rather
/// than a per-arm convention. It was a per-arm convention until 2026-07-31,
/// and two arms — `DeviceNotFound` and `NoActiveSession`, both of which speak
/// the kitchen-speaker-offline error — did not follow it. A real outage was
/// invisible in Loki as a result.
pub(super) fn log_spotify_failure(err: &SpotifyError, query: &str) {
    let diagnostic = failure_diagnostic(err);
    match err {
        SpotifyError::Degraded { reason } => {
            warn!(target: "spotify", diagnostic, reason, "play_spotify failed: degraded")
        }
        SpotifyError::NoResults { query: q } => {
            warn!(target: "spotify", diagnostic, query = %q, "play_spotify failed: no results")
        }
        SpotifyError::DeviceNotFound { name } => {
            // The kitchen Connect receiver is absent from the device list, or
            // a play 404'd against one that was listed a moment earlier. Both
            // speak the offline error and are terminal here.
            warn!(target: "spotify", diagnostic, device = %name, query, "play_spotify failed: device not found")
        }
        SpotifyError::Unreachable(reason) => {
            warn!(target: "spotify", diagnostic, reason, "play_spotify failed: unreachable")
        }
        SpotifyError::TransferFailed { status, body } => {
            warn!(target: "spotify", diagnostic, status, body, "play_spotify failed: transfer 5xx")
        }
        SpotifyError::PlayFailed { status, body } => {
            warn!(target: "spotify", diagnostic, status, body, "play_spotify failed: play 5xx")
        }
        SpotifyError::Rejected { status, body } => {
            warn!(target: "spotify", diagnostic, status, body, "play_spotify failed: 4xx")
        }
        SpotifyError::Validation(message) => {
            warn!(target: "spotify", diagnostic, message, "play_spotify failed: validation")
        }
        SpotifyError::NoActiveSession => {
            warn!(target: "spotify", diagnostic, query, "play_spotify failed: no active session")
        }
    }
}

pub(super) async fn map_spotify_error_ctx(
    ctx: &OrchestratorContext,
    err: SpotifyError,
    query: &str,
) -> SkillFailure {
    // Logs, and yields the label every arm below uses — see `report_failure`.
    let diagnostic = report_failure(&err, query);
    match err {
        SpotifyError::Degraded { .. } => {
            speak_silent_failure(
                ctx,
                SkillFailureKind::SpotifyUnauthorised,
                diagnostic,
                SPOTIFY_NOT_AUTHORISED,
            )
            .await
        }
        SpotifyError::NoResults { .. } => {
            let spoken = format!("I couldn't find anything for {} on Spotify.", query);
            speak_silent_failure_text(ctx, SkillFailureKind::UnknownEntity, diagnostic, &spoken)
                .await
        }
        SpotifyError::DeviceNotFound { .. } => {
            // Deliberate non-reclaim site: this arm is reached from a
            // `play_context` 404 (the device was just enumerated, then a play
            // call 404'd) — NOT the lookup-miss takeover case, which is
            // reclaimed+retried at the `Ok(None)` device-lookup branch in
            // `resolve_and_play`. Reclaiming here would risk a
            // reclaim→retry→404 loop; speak the terminal offline error. See the
            // scope note at the play_context call site.
            speak_silent_failure(
                ctx,
                SkillFailureKind::ResolveFailed,
                diagnostic,
                SPOTIFY_SPEAKER_OFFLINE,
            )
            .await
        }
        SpotifyError::Unreachable(_) => {
            speak_silent_failure(
                ctx,
                SkillFailureKind::SpotifyUnreachable,
                diagnostic,
                SPOTIFY_UNREACHABLE,
            )
            .await
        }
        SpotifyError::TransferFailed { .. } => {
            // Terminal arm — a user-initiated play routes TransferFailed
            // through drift recovery first (`recover_drifted_play`); this is
            // reached when recovery is unavailable or from non-recovering
            // callers. Same spoken error as `Unreachable` (its pre-split home).
            speak_silent_failure(
                ctx,
                SkillFailureKind::SpotifyUnreachable,
                diagnostic,
                SPOTIFY_UNREACHABLE,
            )
            .await
        }
        SpotifyError::PlayFailed { .. } => {
            speak_silent_failure(
                ctx,
                SkillFailureKind::SpotifyPlayFailed,
                diagnostic,
                SPOTIFY_UNREACHABLE,
            )
            .await
        }
        SpotifyError::Rejected { .. } => {
            // Spotify answered and said no (a 4xx, or a 403 "Restriction
            // violated" after which nothing started): it was reachable, so
            // the unreachable wording would be untrue.
            speak_silent_failure(
                ctx,
                SkillFailureKind::SpotifyPlayFailed,
                diagnostic,
                SPOTIFY_PLAY_REFUSED,
            )
            .await
        }
        SpotifyError::Validation(message) => {
            SkillFailure::new(SkillFailureKind::Validation, message).with_tool("play_spotify")
        }
        SpotifyError::NoActiveSession => {
            speak_silent_failure(
                ctx,
                SkillFailureKind::ResolveFailed,
                diagnostic,
                SPOTIFY_SPEAKER_OFFLINE,
            )
            .await
        }
    }
}

pub(super) async fn speak_silent_failure(
    ctx: &OrchestratorContext,
    kind: SkillFailureKind,
    diagnostic: &'static str,
    spoken_text: &'static str,
) -> SkillFailure {
    speak_silent_failure_text(ctx, kind, diagnostic, spoken_text).await
}

pub(super) async fn speak_silent_failure_text(
    ctx: &OrchestratorContext,
    kind: SkillFailureKind,
    diagnostic: &str,
    spoken_text: &str,
) -> SkillFailure {
    let mut failure = SkillFailure::new(kind, diagnostic).with_tool("play_spotify");
    if let Some(diag) = speak_error(&ctx.state, spoken_text).await {
        if let Ok(value) = serde_json::to_value(&diag) {
            failure = failure.with_existing_error_tts(value);
        }
    }
    failure.silent()
}

pub(super) const SPOTIFY_NOT_AUTHORISED: &str = "Sorry, Spotify isn't authorised right now.";
pub(crate) const SPOTIFY_SPEAKER_OFFLINE: &str = "The kitchen speaker isn't online for Spotify.";
pub(super) const SPOTIFY_UNREACHABLE: &str = "Sorry, Spotify isn't reachable right now.";
/// A request Spotify answered and refused. True whatever the cause, which the
/// 2026-11-23 single-track refusals left unexplained.
pub(super) const SPOTIFY_PLAY_REFUSED: &str = "Sorry, Spotify wouldn't play that.";
pub(super) const SPOTIFY_PROMPT_FOR_TARGET: &str = "What would you like to play on Spotify?";
/// F10 bare-play resume confirmation — deliberately generic (not
/// track/context-specific) since music is the primary ack; this is a short
/// spoken cue that something is about to start.
pub(super) const SPOTIFY_RESUME_CONFIRMATION: &str = "Resuming Spotify.";
/// Episode selector resolved no playable episode (out-of-range ordinal,
/// nothing playing for a relative step, or no episode on/before a date).
pub(super) const SPOTIFY_EPISODE_NOT_FOUND: &str = "I couldn't find that episode.";
/// Date selection on a show whose episodes only report month/year
/// precision — we can't honour a by-day request.
pub(super) const SPOTIFY_EPISODE_COARSE_PRECISION: &str =
    "I can't pick an episode by day for that show.";

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Capture {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
        type Writer = Capture;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    /// Run `log_spotify_failure` against `err` under a scoped subscriber and
    /// return everything it wrote.
    fn logged(err: &SpotifyError) -> String {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::fmt()
            .with_writer(Capture(buf.clone()))
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            log_spotify_failure(err, "charli xcx");
        });
        let guard = buf.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&guard).into_owned()
    }

    /// One of every variant. `log_spotify_failure` and `failure_diagnostic`
    /// match exhaustively, so a new `SpotifyError` breaks the build rather
    /// than silently slipping through without a journal line.
    fn all_variants() -> Vec<SpotifyError> {
        vec![
            SpotifyError::Degraded {
                reason: "invalid_grant".into(),
            },
            SpotifyError::NoResults {
                query: "charli xcx".into(),
            },
            SpotifyError::DeviceNotFound {
                name: "Radiobox".into(),
            },
            SpotifyError::Unreachable("connect timeout".into()),
            SpotifyError::TransferFailed {
                status: 500,
                body: "Internal Server Error".into(),
            },
            SpotifyError::PlayFailed {
                status: 502,
                body: "Bad Gateway".into(),
            },
            SpotifyError::Rejected {
                status: 403,
                body: "forbidden".into(),
            },
            SpotifyError::Validation("empty query".into()),
            SpotifyError::NoActiveSession,
        ]
    }

    /// The defect this guards (2026-07-31): `DeviceNotFound` and
    /// `NoActiveSession` spoke "The kitchen speaker isn't online for Spotify."
    /// but emitted NO journal line, while every other arm warned. A real
    /// user-facing outage was therefore invisible in the journal and in Loki —
    /// the failing turn could only be located from an `outcome: resolve_failed`
    /// span plus a silent gap between the search hit and the error TTS.
    #[test]
    fn no_spotify_failure_is_silent_in_the_journal() {
        for err in all_variants() {
            let out = logged(&err);
            assert!(
                out.contains("WARN"),
                "SpotifyError::{err:?} produced no journal line: {out:?}"
            );
        }
    }

    /// The diagnostic label is the grep handle for Loki queries and the span
    /// archive, so it has to be in the line itself, not only in the
    /// `SkillFailure` returned to the caller.
    #[test]
    fn each_failure_line_carries_its_diagnostic_label() {
        for err in all_variants() {
            let expected = failure_diagnostic(&err);
            let out = logged(&err);
            assert!(
                out.contains(expected),
                "SpotifyError::{err:?} line is missing diagnostic {expected:?}: {out:?}"
            );
        }
    }

    /// `report_failure` is what `map_spotify_error_ctx` actually calls, and it
    /// must do both halves: emit the line AND yield the label. If it ever
    /// stopped logging, the mapper would keep compiling and the outage would
    /// go quiet again — so assert the pairing here, not just on the logger.
    #[test]
    fn report_failure_both_logs_and_returns_the_label() {
        for err in all_variants() {
            let buf = Arc::new(Mutex::new(Vec::new()));
            let subscriber = tracing_subscriber::fmt()
                .with_writer(Capture(buf.clone()))
                .with_ansi(false)
                .with_max_level(tracing::Level::WARN)
                .finish();
            let label = tracing::subscriber::with_default(subscriber, || {
                report_failure(&err, "charli xcx")
            });
            let out = {
                let guard = buf.lock().unwrap_or_else(|e| e.into_inner());
                String::from_utf8_lossy(&guard).into_owned()
            };
            assert_eq!(label, failure_diagnostic(&err));
            assert!(
                out.contains("WARN") && out.contains(label),
                "report_failure({err:?}) did not log its label: {out:?}"
            );
        }
    }

    #[test]
    fn the_two_previously_silent_arms_keep_their_diagnostics() {
        assert_eq!(
            failure_diagnostic(&SpotifyError::DeviceNotFound {
                name: "Radiobox".into()
            }),
            "spotify_device_not_found"
        );
        assert_eq!(
            failure_diagnostic(&SpotifyError::NoActiveSession),
            "spotify_no_active_session"
        );
    }
}
