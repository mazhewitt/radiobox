//! Bare "play spotify" handling: resume the last/active Spotify session
//! (warm Connect resume, then a cold replay of this orchestrator's own
//! per-provider memory), or open the clarify follow-up when there is
//! nothing to resume.
//!
//! Extracted verbatim from the pre-split `skills/spotify.rs`.

use radiobox_voice::skill::{
    Clarification, ClarificationKind, FollowUp, IntentVia, SkillFailure, SkillOutcome,
};
use serde_json::json;
use tracing::warn;

use super::failure::{map_spotify_error_ctx, SPOTIFY_PROMPT_FOR_TARGET};
use super::play::lookup_device_and_play;
use super::OrchestratorContext;
use crate::spotify::{SearchResult, SpotifyClient, SpotifyError};

/// How long the bare "play spotify" clarify follow-up window stays open.
/// Mirrors `BBC_FOLLOWUP_WINDOW_MS` (bbc.rs).
const SPOTIFY_CLARIFY_FOLLOWUP_WINDOW_MS: u64 = 10_000;

/// Bare "play spotify" (empty [`StructuredQuery`](crate::spotify::StructuredQuery)) — try to
/// resume the
/// last/active Spotify session (F10). Deliberately rides the SAME client
/// calls the librespot drift-recovery work uses rather than building new
/// session-state machinery (see
/// `.scratch/librespot-connect-session-drift/`). NOTE: this duplicates the
/// warm/cold/seek shape of `playback_ops::resume::resume_spotify` (used by
/// the "resume Spotify" voice command / MCP path) rather than sharing a
/// single helper — see the "known duplication" note in
/// `openspec/changes/spotify-bare-play-resume/proposal.md` for why.
///
/// 1. Warm resume (`PUT /v1/me/player/play`, no body) — this IS the live
///    Spotify Web API player-state check: it succeeds against whatever
///    context/track the account currently has active, and 404s
///    (`NoActiveSession` / `DeviceNotFound`) when there is nothing to
///    resume. A 404 here is ambiguous between "no session" and "the kitchen
///    device is hijacked" — deliberately NOT disambiguated at this step;
///    both fall through to step 2, where a hijack is a device-lookup miss
///    and gets the real reclaim treatment.
/// 2. On a 404, fall back to a cold replay of this orchestrator's own
///    per-provider memory (`ctx.state.last_spotify`, written on every
///    successful play — see D1 above) via [`lookup_device_and_play`] — the
///    SAME device-lookup/reclaim-on-miss/transfer+play/drift-recovery-on-5xx
///    sequence the entity-ful play path uses (`spotify-speaker-reclaim`'s
///    requirement is scoped to "a user-initiated `play_spotify`", not
///    narrowed to entity-ful plays, so a bare play must recover identically).
/// 3. No live session AND no local memory at all → `Ok(None)` — nothing to
///    resume; the caller opens a clarify follow-up rather than erroring.
///    This is the ONLY case that clarifies: once there IS a remembered
///    context, every failure mode of trying to reach it (device hijacked
///    and reclaim fails, transfer keeps 5xxing after drift recovery, or any
///    other Spotify API error) is a genuine, disclosed failure — mapped via
///    the same spoken errors the entity-ful path uses — never silently
///    downgraded to "unsure".
pub(super) async fn try_resume_bare_play(
    ctx: &OrchestratorContext,
    spotify: &SpotifyClient,
) -> Result<Option<String>, SkillFailure> {
    match spotify.resume().await {
        Ok(()) => {
            let name = ctx
                .state
                .playback
                .last_spotify()
                .await
                .map(|last| last.name)
                .unwrap_or_else(|| "Spotify".to_string());
            return Ok(Some(name));
        }
        Err(SpotifyError::NoActiveSession) | Err(SpotifyError::DeviceNotFound { .. }) => {}
        Err(other) => return Err(map_spotify_error_ctx(ctx, other, "Spotify").await),
    }

    let last = ctx.state.playback.last_spotify().await;
    let Some(last) = last else {
        return Ok(None);
    };

    let search = SearchResult {
        uri: last.uri.clone(),
        name: last.name.clone(),
        kind: last.kind.clone(),
        fallback_context_uri: None,
    };
    lookup_device_and_play(ctx, spotify, &search, "Spotify").await?;

    if let Some(pos_ms) = last.position_ms {
        if let Ok(ms) = u32::try_from(pos_ms) {
            if let Err(err) = spotify.seek_to_position_ms(ms).await {
                warn!(
                    target: "spotify",
                    error = %err,
                    "bare-play cold replay seek failed; playing from start"
                );
            }
        }
    }
    Ok(Some(last.name))
}

/// Build the bare-play clarify outcome: a successful turn that OPENS a
/// no-wake follow-up window rather than a validation failure (F10).
/// `confirmation: None` — the `/listen` executor speaks `prompt_spoken`.
/// Open prompt (`RepeatThat`, no candidates) — mirrors `bbc_clarify_outcome`,
/// including threading `heard_text` through as the clarification's
/// `original_query` (and into `result`/`activation_args`) so the nightly
/// turn audit can see what was actually said.
pub(super) fn spotify_bare_play_clarify_outcome(via: IntentVia, heard_text: &str) -> SkillOutcome {
    let clarification = Clarification {
        skill: "spotify".to_string(),
        kind: ClarificationKind::RepeatThat,
        candidates: Vec::new(),
        original_query: heard_text.to_string(),
        prompt_spoken: SPOTIFY_PROMPT_FOR_TARGET.to_string(),
        rounds_used: 0,
        on_dismiss: None,
    };
    SkillOutcome {
        reply_text: None,
        via,
        tool: None,
        result: json!({ "clarify": true, "heard_text": heard_text }),
        confirmation: None,
        activation_args: json!({ "action": "clarify", "heard_text": heard_text }),
        attributed_skill: Some("spotify"),
        follow_up: Some(FollowUp {
            window_ms: SPOTIFY_CLARIFY_FOLLOWUP_WINDOW_MS,
            clarification,
        }),
    }
}
