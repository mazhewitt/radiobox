//! Show → episode resolution for the Spotify skill: the latest-episode
//! default, the explicit episode-selector path, and the [`SelectorMiss`]
//! outcome the caller speaks.
//!
//! Extracted verbatim from the pre-split `skills/spotify.rs`.

use radiobox_voice::skill::{SkillFailure, SkillFailureKind};
use tracing::warn;

use super::failure::{
    speak_silent_failure, SPOTIFY_EPISODE_COARSE_PRECISION, SPOTIFY_EPISODE_NOT_FOUND,
};
use super::OrchestratorContext;
use crate::spotify::{
    classify_episode_selector, select_episode, show_id_from_uri, ContextKind, EpisodeSelector,
    Numerals, SearchResult, SelectErr, SpotifyClient, EPISODE_PAGE_LIMIT,
};

/// Expand a resolved Spotify show pick to its latest episode.
///
/// If `search.kind` is not [`ContextKind::Show`], the pick is returned
/// unchanged (pass-through for tracks, albums, artists, playlists, and
/// already-resolved episodes).
///
/// For a show pick, extracts the show ID from `search.uri` and calls
/// [`SpotifyClient::latest_episode`]. On success the episode `SearchResult`
/// is returned; on any failure (transport error, 5xx, empty episode list,
/// or malformed URI) the original show pick is returned unchanged so the
/// caller can still start playback via `context_uri` (per design D1 —
/// fail-open rather than blocking the play entirely).
pub(crate) async fn expand_show_to_latest_episode(
    spotify: &SpotifyClient,
    search: SearchResult,
) -> SearchResult {
    if search.kind != ContextKind::Show {
        return search;
    }
    let Some(show_id) = show_id_from_uri(&search.uri) else {
        warn!(
            target: "spotify",
            uri = %search.uri,
            "expand_show_to_latest_episode: malformed show URI — falling back to show pick"
        );
        return search;
    };
    match spotify.latest_episode(show_id).await {
        Ok(Some(episode)) => episode,
        Ok(None) => {
            warn!(
                target: "spotify",
                show_id,
                "expand_show_to_latest_episode: no episodes found — falling back to show pick"
            );
            search
        }
        Err(err) => {
            warn!(
                target: "spotify",
                show_id,
                error = %err,
                "expand_show_to_latest_episode: episode lookup failed — falling back to show pick"
            );
            search
        }
    }
}

/// Resolve a show pick to the episode to play, honouring an optional
/// `episode` selector (add-spotify-episode-selector task 4.1).
///
/// - Non-show pick, or no selector → the latest-episode default via
///   [`expand_show_to_latest_episode`] (unchanged add-spotify-podcast-latest
///   behaviour).
/// - Unclassifiable selector token → also the latest default (the spec
///   treats an unrecognised token as "no selector").
/// - Classified selector → fetch one page, read `currently-playing` only on
///   the relative-ordinal path, and [`select_episode`]. A resolved episode
///   becomes the play target; a `SelectErr` is mapped to a spoken `Err`
///   (no play, no silent latest-fallback — D5).
/// - Episode-list lookup failure or an empty page → fall back to the show
///   pick itself (`context_uri`), the same lookup-failure fallback the
///   no-selector path uses.
pub(super) async fn resolve_show_episode(
    ctx: &OrchestratorContext,
    spotify: &SpotifyClient,
    search: SearchResult,
    episode: Option<&str>,
) -> Result<SearchResult, SkillFailure> {
    match resolve_show_episode_pick(spotify, search, episode, today_local()).await {
        Ok(pick) => Ok(pick),
        // A selector was present but resolved nothing — speak a specific
        // error and do NOT play (D5). The two messages are the only
        // spoken outcomes; the play call below is never reached.
        Err(SelectorMiss::CoarsePrecision) => Err(speak_silent_failure(
            ctx,
            SkillFailureKind::ResolveFailed,
            "spotify_episode_coarse_precision",
            SPOTIFY_EPISODE_COARSE_PRECISION,
        )
        .await),
        Err(SelectorMiss::NotFound) => Err(speak_silent_failure(
            ctx,
            SkillFailureKind::ResolveFailed,
            "spotify_episode_not_found",
            SPOTIFY_EPISODE_NOT_FOUND,
        )
        .await),
    }
}

/// A selector resolved no playable episode. Mapped to a spoken response by
/// the ctx-aware [`resolve_show_episode`] wrapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectorMiss {
    /// → "I couldn't find that episode."
    NotFound,
    /// → "I can't pick an episode by day for that show."
    CoarsePrecision,
}

/// Ctx-free core of the show→episode resolution. `today` is injected so the
/// relative-date path is deterministic under test. Returns the
/// `SearchResult` to play (a resolved episode, or — on lookup failure /
/// empty page — the original show pick for the `context_uri` fallback), or
/// a [`SelectorMiss`] when an explicit selector matched nothing.
///
/// This is the genuinely-shared resolution both entry points reach through
/// `resolve_and_play`, so the wiremock matrix below covers the regex-claim
/// handler and the aggregator `dispatch_play_spotify` path identically.
pub(crate) async fn resolve_show_episode_pick(
    spotify: &SpotifyClient,
    search: SearchResult,
    episode: Option<&str>,
    today: chrono::NaiveDate,
) -> Result<SearchResult, SelectorMiss> {
    let selector_token = episode.map(str::trim).filter(|s| !s.is_empty());
    // Only a show pick with a non-empty selector takes the selector path.
    let Some(token) = selector_token.filter(|_| search.kind == ContextKind::Show) else {
        return Ok(expand_show_to_latest_episode(spotify, search).await);
    };

    let selector = classify_episode_selector(token, Numerals::Accept);
    if matches!(
        selector,
        EpisodeSelector::Unrecognised | EpisodeSelector::Topic(_) | EpisodeSelector::Resume
    ) {
        // Unclassifiable token → "no selector" → default latest (spec).
        // `Topic` is the BBC path's class (`bbc-episode-topic-and-list`);
        // Spotify's spec is unchanged, so it joins the unrecognised path
        // here and never reaches `select_episode`.
        return Ok(expand_show_to_latest_episode(spotify, search).await);
    }

    let Some(show_id) = show_id_from_uri(&search.uri) else {
        // A real Show pick always parses; an explicit selector on a
        // malformed URI can't be resolved, so speak rather than guess.
        warn!(
            target: "spotify",
            uri = %search.uri,
            "resolve_show_episode: malformed show URI with selector — not-found"
        );
        return Err(SelectorMiss::NotFound);
    };

    let episodes = match spotify.list_episodes(show_id, EPISODE_PAGE_LIMIT).await {
        Ok(eps) if !eps.is_empty() => eps,
        // Empty page / lookup failure → show-context fallback (the play
        // still starts). This is the carved-out lookup-failure fallback,
        // distinct from a selector that resolves nothing.
        Ok(_) => {
            warn!(
                target: "spotify",
                show_id,
                "resolve_show_episode: no episodes — falling back to show context"
            );
            return Ok(search);
        }
        Err(err) => {
            warn!(
                target: "spotify",
                show_id,
                error = %err,
                "resolve_show_episode: episode list lookup failed — falling back to show context"
            );
            return Ok(search);
        }
    };

    // Read the playing cursor only on the relative-ordinal path (D3).
    let playing_index = if matches!(selector, EpisodeSelector::RelativeOrdinal(_)) {
        match spotify.currently_playing_uri().await {
            Ok(Some(uri)) => episodes.iter().position(|e| e.uri == uri),
            Ok(None) => None,
            Err(err) => {
                warn!(target: "spotify", error = %err, "resolve_show_episode: currently-playing read failed");
                None
            }
        }
    } else {
        None
    };

    match select_episode(&episodes, &selector, playing_index, today) {
        Ok(ep) => Ok(SearchResult {
            uri: ep.uri.clone(),
            name: ep.name.clone(),
            kind: ContextKind::Episode,
            fallback_context_uri: Some(search.uri.clone()),
        }),
        Err(SelectErr::CoarsePrecision) => Err(SelectorMiss::CoarsePrecision),
        // `TopicNotPositional` is unreachable here — a `Topic` token took
        // the default-latest path above — but the miss wording is the same.
        Err(SelectErr::OutOfRange)
        | Err(SelectErr::NothingPlaying)
        | Err(SelectErr::NoEpisodeOnOrBeforeDate)
        | Err(SelectErr::TopicNotPositional) => Err(SelectorMiss::NotFound),
    }
}

/// Today's date in the household's local timezone, for relative-date
/// episode selection.
fn today_local() -> chrono::NaiveDate {
    chrono::Local::now().date_naive()
}
