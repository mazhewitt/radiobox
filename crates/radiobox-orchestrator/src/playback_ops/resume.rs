//! Provider-named resume dispatch ("resume the BBC", "resume Spotify").
//!
//! Single owner of the warm-unpause / cold-replay-with-seek / nothing-playing
//! routing for a [`ResumeTarget`]. Voice (`skills/playback_control/
//! resume_provider.rs`) and MCP (`http/playback.rs`) adapters call
//! [`resume_provider`] and render the [`ResumeProviderOutcome`] into their own
//! envelope / spoken confirmation. See `provider-named-resume` design D2/D4.

use std::sync::Arc;

use radiobox_common::types::ContentType;
use radiobox_voice::ResumeTarget;

use crate::server::{BbcContentKind, ServerState};
use crate::spotify::{Provider, SpotifyError};

use super::PlaybackOpsError;
use crate::skills::episode_play::RESUME_FLOOR_S;

/// Result of a provider-named resume. Carries exactly what the confirmation
/// layer needs to speak the right phrase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResumeProviderOutcome {
    /// BBC live radio resumed: where it was paused, or at the live edge after
    /// a stop (see `resume_bbc`). Confirmation is station-only ("Resuming
    /// Radio 4").
    BbcLive { station_id: String },
    /// BBC on-demand programme resumed.
    BbcOnDemand { title: String },
    /// Spotify resumed (warm unpause or cold replay). Music is the ack — no
    /// spoken confirmation; `name` is carried for logging/observability.
    Spotify { name: String },
    /// The named provider has not played this session (`last_P == None`).
    NothingPlaying { target: ResumeTarget },
}

/// Resolve and execute a provider-named resume. On success (warm or cold)
/// flips `current_provider` to the named provider and marks it playing so the
/// wake/listen duck does not implicitly resume the other provider. Does NOT
/// pause the outgoing provider — on the voice path the listen duck already
/// did; the MCP adapter calls [`pause_other_provider`] first.
pub async fn resume_provider(
    state: &Arc<ServerState>,
    target: ResumeTarget,
) -> Result<ResumeProviderOutcome, PlaybackOpsError> {
    // Decide up front whether the named provider has anything to resume. A
    // provider records its per-provider memory on every successful play, so
    // `None` ⇒ it never played this session ⇒ nothing to resume — and we must
    // NOT pause the *other* (currently-playing) provider in that case.
    let last_bbc = state.playback.last_bbc().await;
    let last_spotify = state.playback.last_spotify().await;
    let resumable = match target {
        ResumeTarget::Bbc => last_bbc.is_some(),
        ResumeTarget::Spotify => last_spotify.is_some(),
    };
    if !resumable {
        return Ok(ResumeProviderOutcome::NothingPlaying { target });
    }
    // Read before the switch below: has the BBC been the provider all along?
    let bbc_is_current = state.playback.current_provider().await == Provider::Bbc;

    // Pause the outgoing provider. On the voice path the listen-window duck
    // already did this (harmless no-op here); the /say text and MCP paths
    // have no duck, so this is where their defensive pause happens. See
    // design D4.
    pause_other_provider(state, target).await;

    let outcome = match target {
        ResumeTarget::Bbc => {
            resume_bbc(state, last_bbc.expect("checked above"), bbc_is_current).await?
        }
        ResumeTarget::Spotify => {
            resume_spotify(state, last_spotify.expect("checked above")).await?
        }
    };

    // Provider switch + duck override on success. See design D4.
    let provider = match target {
        ResumeTarget::Bbc => Provider::Bbc,
        ResumeTarget::Spotify => Provider::Spotify,
    };
    state.playback.switch_provider(provider).await;
    state.conversation.note_provider_playing(provider).await;

    Ok(outcome)
}

/// Defensively pause the *other* provider before resuming `target`. No-op when
/// the other provider has nothing to pause (errors are logged, not
/// propagated).
pub async fn pause_other_provider(state: &Arc<ServerState>, target: ResumeTarget) {
    match target {
        // Resuming BBC → pause Spotify.
        ResumeTarget::Bbc => {
            if state.spotify_client.is_degraded().await.is_none() {
                if let Err(err) = state.spotify_client.pause().await {
                    tracing::debug!(target: "spotify", error = %err, "defensive spotify pause (mcp resume bbc) failed/no-op");
                }
            }
        }
        // Resuming Spotify → pause BBC (mpv via resolver).
        ResumeTarget::Spotify => {
            if let Err(err) = crate::resolve::pause(&state.config).await {
                tracing::debug!(target: "playback_control", error = %err, "defensive bbc pause (mcp resume spotify) failed/no-op");
            }
        }
    }
}

/// Bare-resume core: [`resume_bbc`] then read the resolver `/state`, so the
/// caller can return the unchanged playback envelope. Does not touch
/// `current_provider` or Spotify.
pub(crate) async fn resume_bbc_bare(
    state: &Arc<ServerState>,
    last: crate::server::LastBbc,
) -> Result<serde_json::Value, PlaybackOpsError> {
    // Bare resume is routed here only while the BBC is the current provider.
    resume_bbc(state, last, true).await?;
    crate::resolve::playback_state(&state.config)
        .await
        .map_err(|err| PlaybackOpsError::ResolverSeekFailed(format!("{err}")))
}

/// `bbc_is_current`: the BBC is still the current provider, so a paused live
/// station was paused on the BBC's own watch (the user's "pause", or this
/// turn's wake). False when Spotify has played since: the radio was then left
/// paused by the wake that switched provider, and has been buffering ever
/// since.
async fn resume_bbc(
    state: &Arc<ServerState>,
    last: crate::server::LastBbc,
    bbc_is_current: bool,
) -> Result<ResumeProviderOutcome, PlaybackOpsError> {
    match last.kind {
        BbcContentKind::Live => {
            // Live radio resumes where it was paused, and at the live edge
            // after a stop (Maz, 2026-11-10).
            //
            // Paused: unpause in place. A paused mpv keeps buffering the live
            // stream, so it continues from the paused position and stays that
            // far behind live (measured on mpv 0.40 against the real master
            // URL, 2026-11-10; "back to live" catches up). A fresh /play here
            // skipped whatever was broadcast during the pause.
            //
            // Anything else (stopped, idle, error), or an unpause that did not
            // leave a stream that plays (a stall episode's held respawn answers
            // `loading`, a dead mpv `idle`): rejoin the live edge with a fresh
            // resolve, which also resets the resolver's stall ledger.
            //
            // Also live when Spotify has played since: switching provider is
            // not a pause, and an unpause there would replay the radio from
            // the moment Spotify started.
            if !(bbc_is_current && unpause_paused_live(state).await) {
                crate::resolve::play(
                    &state.config,
                    ContentType::LiveRadio,
                    &last.station_or_title,
                )
                .await
                .map_err(|err| PlaybackOpsError::ResolverSeekFailed(format!("{err}")))?;
            }
            Ok(ResumeProviderOutcome::BbcLive {
                station_id: last.station_or_title,
            })
        }
        BbcContentKind::OnDemand => {
            // On-demand: warm-unpause-first (position preserved); cold replay +
            // seek to the stored cursor when the session has died. On-demand
            // streams are seekable, so resuming the exact position is reliable.
            let resolver_state = crate::resolve::playback_state(&state.config).await.ok();
            let state_str = resolver_state
                .as_ref()
                .and_then(|v| v.get("state").and_then(|s| s.as_str()))
                .unwrap_or("idle");
            let warm = matches!(state_str, "paused" | "playing");
            // The confirmation and the replayed candidate name the PROGRAMME,
            // never the remembered envelope title (see `LastBbc::programme_label`
            // — that field is the episode title, or the composed
            // "<programme> — <episode>", depending on which won the race with
            // mpv's `media-title` event).
            let programme_label = last.programme_label().to_string();
            if warm {
                crate::resolve::unpause(&state.config)
                    .await
                    .map_err(|err| PlaybackOpsError::ResolverSeekFailed(format!("{err}")))?;
                return Ok(ResumeProviderOutcome::BbcOnDemand {
                    title: programme_label,
                });
            }
            match (last.programme_id.as_deref(), last.episode_pid.as_deref()) {
                // Cold replay of the exact episode we were playing. The resume
                // point lives in the resolver's per-episode memory, so read the
                // listing BEFORE replaying — starting playback overwrites that
                // episode's position with 0.
                (Some(programme_id), Some(episode_pid)) => {
                    let resume_from_s =
                        episode_resume_point(state, programme_id, episode_pid).await;

                    let candidate = crate::ranking::Candidate {
                        programme_id: programme_id.to_string(),
                        title: programme_label.clone(),
                        href: format!("/sounds/brand/{programme_id}"),
                        source: Some("tier1".to_string()),
                        score: None,
                        phonetic: false,
                    };
                    crate::resolve::play_chosen(&state.config, &candidate, Some(episode_pid))
                        .await
                        .map_err(|err| PlaybackOpsError::ResolverSeekFailed(format!("{err}")))?;

                    // Seek to the resolver's resume point when it has one (skip
                    // 0 / unknown — the episode already starts there).
                    if let Some(pos) = resume_from_s {
                        if pos >= 1.0 {
                            use crate::resolve::{seek, SeekMode};
                            seek(&state.config, pos as u32, SeekMode::Absolute)
                                .await
                                .map_err(|err| {
                                    PlaybackOpsError::ResolverSeekFailed(format!("{err}"))
                                })?;
                        }
                    }
                }
                // Legacy / Tier 3: no episode identity recorded — fall back to
                // a re-resolve by the PROGRAMME name (not the envelope title,
                // which may be "<programme> — <episode>"), from the start.
                _ => {
                    crate::resolve::play(&state.config, ContentType::Audio, &programme_label)
                        .await
                        .map_err(|err| PlaybackOpsError::ResolverSeekFailed(format!("{err}")))?;
                }
            }
            Ok(ResumeProviderOutcome::BbcOnDemand {
                title: programme_label,
            })
        }
    }
}

/// Unpause a paused resolver session in place. True when the resolver was
/// `paused` and the unpause left it `playing` (or still reporting `paused`:
/// mpv's own state event can trail the reply). False when there was nothing
/// paused or the unpause did not produce a playing stream; the caller then
/// starts the station afresh. Fails closed to that fresh start: any resolver
/// error here is logged, not propagated.
async fn unpause_paused_live(state: &Arc<ServerState>) -> bool {
    let state_of = |v: &serde_json::Value| {
        v.get("state")
            .and_then(|s| s.as_str())
            .unwrap_or("idle")
            .to_string()
    };
    let before = match crate::resolve::playback_state(&state.config).await {
        Ok(v) => state_of(&v),
        Err(_) => return false,
    };
    if before != "paused" {
        return false;
    }
    match crate::resolve::unpause(&state.config).await {
        Ok(v) => {
            let after = state_of(&v);
            let resumed = matches!(after.as_str(), "playing" | "paused");
            if !resumed {
                tracing::info!(
                    target: "playback_control",
                    after,
                    "live unpause did not resume a stream; rejoining the live edge"
                );
            }
            resumed
        }
        Err(err) => {
            tracing::warn!(
                target: "playback_control",
                error = %err,
                "live unpause failed; rejoining the live edge"
            );
            false
        }
    }
}

/// The resolver's stored resume point for `episode_pid`, or `None` when the
/// listing is unavailable or the episode has no memory. Fails open: a resume
/// must still replay the episode (from the start) if the listing call fails.
///
/// The resolver already applies [`RESUME_FLOOR_S`], but so do the other two
/// call sites (`episode_play::resume_point`, `bbc::dispatch_episode_answer`):
/// a stale resolver must not make this one path seek to a trivial position.
async fn episode_resume_point(
    state: &Arc<ServerState>,
    programme_id: &str,
    episode_pid: &str,
) -> Option<f64> {
    match crate::resolve::programme_episodes(&state.config, programme_id, None).await {
        Ok(listing) => listing
            .episodes
            .into_iter()
            .find(|e| e.episode_pid == episode_pid)
            .and_then(|e| e.resume_from_s)
            .filter(|s| *s >= RESUME_FLOOR_S),
        Err(err) => {
            tracing::warn!(
                target: "playback_control",
                error = %err,
                programme_id,
                episode_pid,
                "episode listing unavailable on cold bbc resume; replaying from the start"
            );
            None
        }
    }
}

async fn resume_spotify(
    state: &Arc<ServerState>,
    last: crate::server::LastSpotify,
) -> Result<ResumeProviderOutcome, PlaybackOpsError> {
    if let Some(reason) = state.spotify_client.is_degraded().await {
        // We have a record but the client can't act — surface the error.
        return Err(PlaybackOpsError::SpotifyUnauthorised(reason));
    }

    // Warm resume first — Connect usually keeps queue + position across a
    // switch. Only NoActiveSession / DeviceNotFound means the session is gone.
    match state.spotify_client.resume().await {
        Ok(()) => return Ok(ResumeProviderOutcome::Spotify { name: last.name }),
        Err(SpotifyError::NoActiveSession) | Err(SpotifyError::DeviceNotFound { .. }) => {
            // Fall through to cold replay.
        }
        Err(other) => return Err(PlaybackOpsError::SpotifyRestartFailed(format!("{other}"))),
    }

    // Cold replay from the recorded context.
    state
        .spotify_client
        .replay_context(&last.uri, &last.kind)
        .await
        .map_err(|err| match err {
            SpotifyError::NoActiveSession => PlaybackOpsError::SpotifyNoActiveSession,
            SpotifyError::Degraded { reason } => PlaybackOpsError::SpotifyUnauthorised(reason),
            SpotifyError::DeviceNotFound { name } => PlaybackOpsError::SpotifyDeviceNotFound(name),
            other => PlaybackOpsError::SpotifyRestartFailed(format!("{other}")),
        })?;
    // Seek to the stored position when we have one (warm resume keeps it for
    // the common case, so this is usually `None` → restart context).
    if let Some(pos_ms) = last.position_ms {
        if let Ok(ms) = u32::try_from(pos_ms) {
            if let Err(err) = state.spotify_client.seek_to_position_ms(ms).await {
                tracing::warn!(target: "spotify", error = %err, "cold replay seek failed; playing from start");
            }
        }
    }
    Ok(ResumeProviderOutcome::Spotify { name: last.name })
}

#[cfg(test)]
#[path = "resume_tests.rs"]
mod tests;
