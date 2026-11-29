//! The Spotify resolve→play composition shared by both entry points: search,
//! show→episode resolution, device lookup (with reclaim-on-miss), transfer +
//! play (with drift recovery), and the `current_provider` switch.
//!
//! Extracted verbatim from the pre-split `skills/spotify.rs`.

use crate::playback_memory::PlaybackMemory;
use radiobox_voice::skill::{
    Confirmation, IntentVia, SkillFailure, SkillFailureKind, SkillOutcome,
};
use serde_json::json;

use super::episodes::resolve_show_episode;
use super::failure::{
    map_spotify_error_ctx, speak_silent_failure, SPOTIFY_RESUME_CONFIRMATION,
    SPOTIFY_SPEAKER_OFFLINE,
};
use super::recovery::{reclaim_kitchen_device_with_window, recover_drifted_play};
use super::resume::{spotify_bare_play_clarify_outcome, try_resume_bare_play};
use super::{OrchestratorContext, DEVICE_NAME};
use crate::spotify::{
    Provider, SearchOutcome, SearchResult, SpotifyClient, SpotifyError, StructuredQuery,
};

/// Shared resolve→play composition for both Spotify entry points: the
/// regex-claim [`SpotifySkill::play_spotify_handler`] and the aggregator
/// [`dispatch_play_spotify`]. Takes the client/provider handles directly
/// so it is agnostic to whether they came from a live `SpotifySkill`
/// instance (`&self.spotify`) or from `ctx.state`. The two entry points
/// stay as thin wrappers (one is a `&self` method, the other a free
/// function reading `ctx.state`); only this genuinely-shared middle is
/// deduplicated. See `add-spotify-podcast-latest` design D3.
///
/// Steps: validate non-empty → structured search → device lookup →
/// transfer + play → flip `current_provider = Spotify`. Errors map via
/// the shared [`map_spotify_error_ctx`].
///
/// [`SpotifySkill::play_spotify_handler`]: super::SpotifySkill::play_spotify_handler
/// [`dispatch_play_spotify`]: super::aggregator::dispatch_play_spotify
pub(super) async fn resolve_and_play(
    ctx: &OrchestratorContext,
    spotify: &SpotifyClient,
    playback: &PlaybackMemory,
    q: StructuredQuery,
    heard_text: &str,
    via: IntentVia,
) -> Result<SkillOutcome, SkillFailure> {
    if q.is_empty() {
        // No structured field AND no freeform query — bare "play spotify"
        // (F10). Resume the last/active session rather than treating this
        // as a validation error (D7 superseded — see
        // `.scratch/archive/voice-reliability/05-spotify-entity-and-bare-play.md`
        // and `openspec/changes/spotify-bare-play-resume/`).
        return match try_resume_bare_play(ctx, spotify).await {
            Ok(Some(_name)) => {
                playback.switch_provider(Provider::Spotify).await;
                ctx.state
                    .conversation
                    .note_provider_playing(Provider::Spotify)
                    .await;
                Ok(SkillOutcome {
                    reply_text: None,
                    via,
                    tool: Some("play_spotify".to_string()),
                    result: json!({
                        "action": "resume_session",
                        "state": "playing",
                        "heard_text": heard_text,
                    }),
                    confirmation: Some(Confirmation::text(SPOTIFY_RESUME_CONFIRMATION)),
                    activation_args: json!({ "action": "resume_session" }),
                    attributed_skill: Some("spotify"),
                    follow_up: None,
                })
            }
            Ok(None) => Ok(spotify_bare_play_clarify_outcome(via, heard_text)),
            Err(failure) => Err(failure),
        };
    }
    let label = q.display_label();

    // 1. Structured search. The builder serialises filled fields into
    //    Spotify's `q=field:"value"` syntax and selects `type=` to
    //    match the dominant field. resolve_outcome then picks per the
    //    cascade (track → album → playlist → fallback heuristic).
    //    `search_structured` itself runs the fallback ladder (F6 —
    //    `.scratch/archive/voice-reliability/05-spotify-entity-and-bare-play.md` /
    //    `openspec/changes/spotify-search-fallback-ladder/`): a structured
    //    Empty is retried once as a free-text search against the same
    //    `type=` before this call returns Empty, so this site stays a
    //    single call regardless.
    let outcome = match spotify.search_structured(&q).await {
        Ok(o) => o,
        Err(err) => return Err(map_spotify_error_ctx(ctx, err, &label).await),
    };
    let (search, phonetic_artist) = match outcome {
        SearchOutcome::Pick(r) => (r, false),
        SearchOutcome::PhoneticArtist(r) => (r, true),
        SearchOutcome::Empty => {
            return Err(map_spotify_error_ctx(
                ctx,
                SpotifyError::NoResults {
                    query: label.clone(),
                },
                &label,
            )
            .await);
        }
    };

    // 1b. Show → episode resolution. With no `episode` selector this is
    //     the latest-episode default (add-spotify-podcast-latest D1):
    //     "play the podcast X" plays the most-recent episode. With a
    //     selector present it resolves the chosen episode by ordinal or
    //     relative date (add-spotify-episode-selector). On lookup failure
    //     or no episodes, falls back to the show pick itself (played via
    //     `context_uri`) so the play still starts. When a selector is
    //     present but resolves nothing, this speaks a specific error and
    //     returns `Err` — it does NOT silently fall back to latest (D5).
    let search = match resolve_show_episode(ctx, spotify, search, q.episode.as_deref()).await {
        Ok(s) => s,
        Err(failure) => return Err(failure),
    };

    // 2+3. Device lookup (reclaim-on-miss) → transfer + play (drift-recovery
    //    on transfer 5xx). Shared with the bare-play cold-replay leg
    //    (`try_resume_bare_play`) via `lookup_device_and_play` — see F10
    //    (`openspec/changes/spotify-bare-play-resume/`): a bare "play
    //    spotify" that falls back to replaying this orchestrator's own
    //    per-provider memory gets the SAME hijack/drift recovery treatment
    //    as an entity-ful play, not a bare terminal error.
    lookup_device_and_play(ctx, spotify, &search, &label).await?;

    // 4. Provider switch (D1) + per-provider memory for "resume Spotify".
    //    Warm resume (Connect) keeps position for the common case, so
    //    position_ms starts `None`; a cold replay restarts the context. See
    //    provider-named-resume design D1.
    playback
        .record_spotify_play(crate::server::LastSpotify {
            uri: search.uri.clone(),
            kind: search.kind.clone(),
            name: search.name.clone(),
            position_ms: None,
        })
        .await;
    ctx.state
        .conversation
        .note_provider_playing(Provider::Spotify)
        .await;

    // Best-effort: match the A10 speaker EQ to the content (podcast → speech).
    ctx.state
        .apply_content_eq(crate::eq::classify_spotify(&search.kind))
        .await;

    let context_type = search.kind.as_str();
    let result = json!({
        "context_type": context_type,
        "context_uri": search.uri,
        "context_name": search.name,
        "device_name": DEVICE_NAME,
        "state": "playing",
        "heard_text": heard_text,
    });

    Ok(SkillOutcome {
        reply_text: None,
        via,
        tool: Some("play_spotify".to_string()),
        result,
        // Music is the ack — no spoken confirmation (per design / proposal),
        // except a sound-alike artist pick, which names what it guessed so a
        // wrong guess costs one "stop" (search-improvements/16).
        confirmation: phonetic_artist
            .then(|| Confirmation::text(format!("Playing {}", search.name))),
        activation_args: json!({
            "query": label,
            "context_type": context_type,
            "context_uri": search.uri,
            "context_name": search.name,
        }),
        attributed_skill: Some("spotify"),
        follow_up: None,
    })
}

/// Device lookup by name (D2 — no cached id) → reclaim-on-miss → transfer +
/// play → drift-recovery-on-transfer-5xx. Extracted from `resolve_and_play`
/// so the bare-play cold-replay leg (`try_resume_bare_play`) gets the SAME
/// hijack/drift recovery treatment as an entity-ful play, per the
/// `spotify-speaker-reclaim` requirement's scope ("a user-initiated
/// `play_spotify`" — not narrowed to entity-ful plays) — see F10
/// (`openspec/changes/spotify-bare-play-resume/`).
///
/// Note on scope: a 404 at the *play* step (after a device WAS just
/// enumerated) surfaces as `SpotifyError::DeviceNotFound` and
/// `map_spotify_error_ctx` speaks the offline error WITHOUT a reclaim. This
/// is deliberate (and spec-aligned): reclaim is scoped to the device-
/// *lookup* miss (`Ok(None)` — the device is absent from
/// `/v1/me/player/devices`, the takeover symptom the spec describes). A 404
/// at play time means a fresh takeover in the lookup→play window is an
/// independent, rarer race; reclaiming here would restart librespot after
/// we already retried once and risks a reclaim→retry→404 loop. Left as the
/// terminal spoken error.
///
/// A transfer 5xx, by contrast, IS recovered here: against a listed device
/// it is the listed-but-drifted librespot signature
/// (spotify-connect-drift-recovery), and after a reclaim it is the dying
/// pre-restart process losing the race (spotify-speaker-reclaim). Either
/// way `recover_drifted_play` restarts librespot (or resumes the reclaim
/// window) and retries the play exactly once more — at most two play
/// attempts per turn.
pub(super) async fn lookup_device_and_play(
    ctx: &OrchestratorContext,
    spotify: &SpotifyClient,
    search: &SearchResult,
    label: &str,
) -> Result<(), SkillFailure> {
    let (device, reclaim_window) = match spotify.lookup_device_by_name(DEVICE_NAME).await {
        Ok(Some(d)) => (d, None),
        Ok(None) => {
            // No `Radiobox` in the kitchen account's device list — likely a
            // Spotify Connect takeover by another household account, which
            // rebinds librespot to their account and evicts the kitchen one.
            // Every path through here is a user-initiated play (background
            // audio-ducking pause/unpause never reach here), so attempt a
            // reclaim of the kitchen Connect device and, if it re-registers
            // within the timeout, retry the play. The reclaim window is
            // kept: a transfer 5xx on the retried play resumes polling
            // within it for one further retry (librespot-drift-auto-recovery
            // D3). The spoken offline error is the terminal fallback when
            // reclaim does not restore the device. See `spotify-speaker-reclaim`.
            match reclaim_kitchen_device_with_window(ctx).await {
                Some((d, window)) => (d, Some(window)),
                None => {
                    return Err(speak_silent_failure(
                        ctx,
                        SkillFailureKind::ResolveFailed,
                        "spotify_device_not_found",
                        SPOTIFY_SPEAKER_OFFLINE,
                    )
                    .await);
                }
            }
        }
        Err(err) => return Err(map_spotify_error_ctx(ctx, err, label).await),
    };

    // Pass `search.kind` so play_context picks the right body shape
    // (uris=[...] for Track/Episode, context_uri=... for everything else).
    if let Err(err) = spotify
        .play_with_context_fallback(
            &search.uri,
            &search.kind,
            &device,
            search.fallback_context_uri.as_deref(),
        )
        .await
    {
        match err {
            SpotifyError::TransferFailed { .. } => {
                recover_drifted_play(ctx, spotify, search, reclaim_window, label, err).await?;
            }
            other => return Err(map_spotify_error_ctx(ctx, other, label).await),
        }
    }
    Ok(())
}
