//! Librespot device recovery for the Spotify skill: reclaiming the kitchen
//! Connect device after a takeover, and restarting-then-retrying a play
//! whose transfer 5xx'd against a drifted librespot.
//!
//! Extracted verbatim from the pre-split `skills/spotify.rs`.

use radiobox_voice::skill::{SkillFailure, SkillFailureKind};
use tracing::warn;

use super::failure::{
    map_spotify_error_ctx, speak_silent_failure, SPOTIFY_SPEAKER_OFFLINE, SPOTIFY_UNREACHABLE,
};
use super::{OrchestratorContext, DEVICE_NAME};
use crate::reclaim::RestartWait;
use crate::spotify::{DeviceInfo, SearchResult, SpotifyClient, SpotifyError};

/// User-initiated Spotify play found no `Radiobox` device (or the reclaim
/// voice command was invoked) — drive a reclaim of the kitchen Connect device
/// and return it once it re-registers in the kitchen account's device list, or
/// `None` if reclaim is disabled or does not restore the device within the
/// timeout.
///
/// Shared by the auto-reclaim play path ([`resolve_and_play`]) and the explicit
/// reclaim voice command so both drive the identical signal-then-poll cycle
/// through [`crate::reclaim::ReclaimClient`]: it signals the privilege-separated
/// host trigger (which restores the kitchen credential blob and restarts
/// librespot) and polls `GET /v1/me/player/devices` for `Radiobox`.
///
/// [`resolve_and_play`]: super::play::resolve_and_play
pub(crate) async fn reclaim_kitchen_device(ctx: &OrchestratorContext) -> Option<DeviceInfo> {
    reclaim_kitchen_device_with_window(ctx)
        .await
        .map(|(device, _)| device)
}

/// [`reclaim_kitchen_device`] plus the [`RestartWait`] window the device was
/// recovered in, so the play path can resume polling within the same window
/// if the retried play's transfer 5xxs (librespot-drift-auto-recovery D3).
pub(super) async fn reclaim_kitchen_device_with_window(
    ctx: &OrchestratorContext,
) -> Option<(DeviceInfo, RestartWait)> {
    let window = ctx.state.reclaim.begin_restart_wait().await?;
    let spotify = ctx.state.spotify_client.clone();
    let device = window
        .wait_for(move || {
            let spotify = spotify.clone();
            async move {
                spotify
                    .lookup_device_by_name(DEVICE_NAME)
                    .await
                    .ok()
                    .flatten()
            }
        })
        .await?;
    Some((device, window))
}

/// A user-initiated play's transfer 5xx'd — recover by restarting librespot
/// and retrying the play exactly once more within a bounded window
/// (spotify-connect-drift-recovery / spotify-speaker-reclaim).
///
/// Two arrivals:
/// - `reclaim_window: Some(_)` — the play was already the post-reclaim retry
///   and its transfer hit the dying pre-restart librespot (the 2026-07-11
///   race). Resume polling the SAME window (restart already in flight via the
///   reclaim trigger) and retry once more; on expiry speak the offline error.
/// - `reclaim_window: None` — the device was listed but drifted. Signal the
///   restart-only force-stop trigger (credentials are fine — this is drift,
///   not hijack, so the credential-restoring reclaim oneshot is the wrong
///   tool; D4) and wait on a fresh reclaim-shaped window; on expiry speak the
///   unreachable error.
pub(super) async fn recover_drifted_play(
    ctx: &OrchestratorContext,
    spotify: &SpotifyClient,
    search: &SearchResult,
    reclaim_window: Option<RestartWait>,
    label: &str,
    original_err: SpotifyError,
) -> Result<(), SkillFailure> {
    let from_reclaim = reclaim_window.is_some();
    let window = match reclaim_window {
        Some(window) => Some(window),
        None => begin_drift_restart(ctx).await,
    };
    let Some(window) = window else {
        // Force-stop disabled (e.g. dev VM) or the sentinel write failed —
        // no recovery possible; map the transfer failure as before.
        return Err(map_spotify_error_ctx(ctx, original_err, label).await);
    };

    warn!(
        target: "spotify",
        error = %original_err,
        from_reclaim,
        "transfer failed — waiting for librespot restart, then retrying the play once"
    );
    let device = window
        .wait_for(|| async {
            spotify
                .lookup_device_by_name(DEVICE_NAME)
                .await
                .ok()
                .flatten()
        })
        .await;
    match device {
        Some(device) => match spotify
            .play_with_context_fallback(
                &search.uri,
                &search.kind,
                &device,
                search.fallback_context_uri.as_deref(),
            )
            .await
        {
            Ok(()) => Ok(()),
            Err(err) if from_reclaim => {
                // Spec (spotify-speaker-reclaim): the final retry failing is
                // the reclaim path's terminal fallback — the offline error.
                warn!(target: "spotify", error = %err, "post-reclaim final retry failed");
                Err(speak_silent_failure(
                    ctx,
                    SkillFailureKind::ResolveFailed,
                    "spotify_device_not_found",
                    SPOTIFY_SPEAKER_OFFLINE,
                )
                .await)
            }
            Err(err) => Err(map_spotify_error_ctx(ctx, err, label).await),
        },
        None if from_reclaim => Err(speak_silent_failure(
            ctx,
            SkillFailureKind::ResolveFailed,
            "spotify_device_not_found",
            SPOTIFY_SPEAKER_OFFLINE,
        )
        .await),
        None => Err(speak_silent_failure(
            ctx,
            SkillFailureKind::SpotifyUnreachable,
            "spotify_unreachable",
            SPOTIFY_UNREACHABLE,
        )
        .await),
    }
}

/// Signal the restart-only force-stop host trigger for listed-but-drifted
/// recovery and return the completion-stamp wait window, or `None` when the
/// trigger is disabled or the sentinel write fails. On
/// [`crate::forcestop::SignalOutcome::Cooldown`] the window anchors to the
/// prior signal's wall time — that signal's restart is the one in flight.
async fn begin_drift_restart(ctx: &OrchestratorContext) -> Option<RestartWait> {
    // Captured BEFORE the sentinel write so the host completion stamp always
    // compares strictly later.
    let signal_wall = std::time::SystemTime::now();
    match ctx.state.forcestop.signal().await {
        Ok(outcome) if outcome.stopping() => {
            let wall = if outcome == crate::forcestop::SignalOutcome::Cooldown {
                ctx.state
                    .forcestop
                    .last_signal_wall()
                    .await
                    .unwrap_or(signal_wall)
            } else {
                signal_wall
            };
            Some(ctx.state.reclaim.restart_wait_from(wall))
        }
        Ok(_) => None,
        Err(e) => {
            warn!(target: "spotify", error = %e, "failed to signal drift restart trigger");
            None
        }
    }
}
