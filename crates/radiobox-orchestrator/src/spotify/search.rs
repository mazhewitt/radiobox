use reqwest::Method;
use serde::Deserialize;
use tracing::{info, warn};

use super::http_client::urlencode;
use super::types::{ContextKind, SearchOutcome, SearchResult, SpotifyError, StructuredQuery};
use super::SpotifyClient;

#[path = "search_phonetic.rs"]
mod phonetic;
use phonetic::phonetic_keys;

#[derive(Deserialize, Debug)]
struct SearchResponse {
    #[serde(default)]
    artists: Option<SearchPage<RawArtist>>,
    #[serde(default)]
    albums: Option<SearchPage<RawAlbum>>,
    #[serde(default)]
    playlists: Option<SearchPage<RawPlaylist>>,
    #[serde(default)]
    tracks: Option<SearchPage<RawTrack>>,
    #[serde(default)]
    shows: Option<SearchPage<RawShow>>,
}

#[derive(Deserialize, Debug)]
struct SearchPage<T> {
    items: Vec<Option<T>>,
}

#[derive(Deserialize, Debug)]
struct RawTrack {
    uri: String,
    name: String,
    #[serde(default)]
    #[allow(dead_code)]
    popularity: Option<u32>,
    /// Deserialised-but-unread until `04-spotify-side` §A (match
    /// confidence: compare the returned artist against the requested one).
    #[serde(default)]
    #[allow(dead_code)]
    artists: Vec<RawArtistRef>,
    /// The track's album: the fallback context when Spotify refuses the
    /// track's own play (see [`SearchResult::fallback_context_uri`]).
    #[serde(default)]
    album: Option<RawAlbumRef>,
}

/// A track's album URI, if the search result carried one.
fn track_album_uri(t: &RawTrack) -> Option<String> {
    t.album
        .as_ref()
        .map(|a| a.uri.clone())
        .filter(|uri| !uri.is_empty())
}

/// Nested artist reference carried by track and album objects.
#[derive(Deserialize, Debug)]
struct RawArtistRef {
    #[serde(default)]
    #[allow(dead_code)]
    name: String,
    #[serde(default)]
    #[allow(dead_code)]
    uri: String,
}

/// Nested album reference carried by track objects.
#[derive(Deserialize, Debug)]
struct RawAlbumRef {
    #[serde(default)]
    #[allow(dead_code)]
    name: String,
    #[serde(default)]
    uri: String,
}

#[derive(Deserialize, Debug)]
struct RawArtist {
    uri: String,
    name: String,
    #[serde(default)]
    popularity: Option<u32>,
}

#[derive(Deserialize, Debug)]
struct RawAlbum {
    uri: String,
    name: String,
    #[allow(dead_code)]
    popularity: Option<u32>,
    /// Deserialised-but-unread until `04-spotify-side` §A (match
    /// confidence on album hits).
    #[serde(default)]
    #[allow(dead_code)]
    artists: Vec<RawArtistRef>,
}

#[derive(Deserialize, Debug)]
struct RawPlaylist {
    uri: String,
    name: String,
    #[serde(default)]
    owner: Option<RawPlaylistOwner>,
}

#[derive(Deserialize, Debug)]
struct RawPlaylistOwner {
    id: String,
}

#[derive(Deserialize, Debug)]
struct RawShow {
    uri: String,
    name: String,
}

impl SpotifyClient {
    /// Thin wrapper: freeform-only search. Callers that haven't
    /// migrated to structured fields use this. Equivalent to building
    /// a `StructuredQuery::from_query(q)` and calling
    /// [`search_structured`](Self::search_structured).
    pub async fn search(&self, query: &str) -> Result<SearchOutcome, SpotifyError> {
        self.search_structured(&StructuredQuery::from_query(query))
            .await
    }

    /// Structured-field search with a single free-text fallback rung
    /// (F6 — `.scratch/archive/voice-reliability/05-spotify-entity-and-bare-play.md`
    /// / `openspec/changes/spotify-search-fallback-ladder/`). Serialises the
    /// populated fields into Spotify's `q=field:"value"` syntax (per the Web
    /// API docs) and selects `type=` from the dominant field:
    ///
    /// - `track:` → `type=track`
    /// - `album:` → `type=album`
    /// - `playlist:` → `type=playlist` (no field-filter, since
    ///   Spotify's `playlist:` filter isn't documented — pass the
    ///   playlist name as a bare query)
    /// - `artist:` only → `type=artist,album,playlist` (current
    ///   heuristic territory)
    /// - `genre`/`year` only → `type=track,album` (genre/year apply
    ///   to both)
    /// - no structured fields → `type=artist,album,playlist` with
    ///   the freeform `query` blob
    ///
    /// If the structured attempt (rung "structured") comes back
    /// [`SearchOutcome::Empty`], and the free-text rendering of the same
    /// fields (bare words, no `field:` qualifiers, no quotes) differs from
    /// the structured `q=`, retry ONCE against the same `type=` selection
    /// (rung "freetext"). This is the fix for F6: a scoped extraction that
    /// yields a title-only field query (e.g. `track:"music fashion film"`
    /// with no `artist`) can miss Spotify's field-filtered search even
    /// though the content is resolvable via a plain-words search. When the
    /// free-text rendering is identical to the structured `q=` (e.g. an
    /// artist-only or freeform-query search, which is already bare), the
    /// second call is skipped as redundant. Every attempt logs one
    /// greppable line (`target: "spotify"`, event `spotify search attempt`)
    /// with the serialised `q`, `type=`, rung, and hit/miss, for the
    /// nightly search-quality audit (issue 06).
    pub async fn search_structured(
        &self,
        q: &StructuredQuery,
    ) -> Result<SearchOutcome, SpotifyError> {
        if q.is_empty() {
            return Err(SpotifyError::Validation("empty query".to_string()));
        }
        let (query_str, types) = build_search_query(q);
        if query_str.trim().is_empty() {
            return Err(SpotifyError::Validation("empty query".to_string()));
        }

        let outcome = self.run_search(q, &query_str, types, "structured").await?;
        if !matches!(outcome, SearchOutcome::Empty) {
            return Ok(outcome);
        }

        let freetext_query = build_freetext_query(q);
        if freetext_query.trim().is_empty() || freetext_query == query_str {
            // Nothing to retry with, or the free-text rendering is
            // identical to what was already tried (e.g. artist-only /
            // playlist-only / freeform-query searches are already bare).
            return Ok(SearchOutcome::Empty);
        }
        self.run_search(q, &freetext_query, types, "freetext").await
    }

    /// Execute a single search HTTP call against `query_str`/`types`,
    /// resolve the response into a pick via the existing cascade (which
    /// reads the *structured* `q` to decide dominant-field pick semantics,
    /// independent of which rung's `query_str` was actually sent), and log
    /// the attempt.
    async fn run_search(
        &self,
        q: &StructuredQuery,
        query_str: &str,
        types: &'static str,
        rung: &'static str,
    ) -> Result<SearchOutcome, SpotifyError> {
        let path = format!(
            "/v1/search?type={}&limit=5&q={}",
            types,
            urlencode(query_str)
        );
        let resp = self.api_request(Method::GET, &path, None).await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if status.is_server_error() {
            warn!(
                target: "spotify",
                rung,
                q = query_str,
                types,
                status = status.as_u16(),
                "spotify search attempt: server error"
            );
            return Err(SpotifyError::Unreachable(format!(
                "/search HTTP {}: {}",
                status, text
            )));
        }
        if !status.is_success() {
            warn!(
                target: "spotify",
                rung,
                q = query_str,
                types,
                status = status.as_u16(),
                "spotify search attempt: rejected"
            );
            return Err(SpotifyError::Rejected {
                status: status.as_u16(),
                body: text,
            });
        }
        let parsed: SearchResponse = serde_json::from_str(&text)
            .map_err(|e| SpotifyError::Unreachable(format!("parse search: {}: {}", e, text)))?;
        let top_artist = parsed
            .artists
            .as_ref()
            .and_then(|a| a.items.iter().flatten().next())
            .map(|a| a.name.clone());
        let outcome = resolve_outcome(parsed, q);
        log_search_attempt(rung, query_str, types, &outcome, top_artist.as_deref());
        Ok(outcome)
    }
}

/// The greppable `spotify search attempt` line for one resolved search.
fn log_search_attempt(
    rung: &str,
    query_str: &str,
    types: &str,
    outcome: &SearchOutcome,
    top_artist: Option<&str>,
) {
    let (picked, phonetic) = match outcome {
        SearchOutcome::Pick(r) => (Some(r), false),
        SearchOutcome::PhoneticArtist(r) => (Some(r), true),
        SearchOutcome::Empty => (None, false),
    };
    let hit = picked.is_some();
    // The top artist only when the artist path didn't take the pick — the
    // Gate-1 signal for "Spotify had the artist but we played something else".
    let top_artist = top_artist.filter(|_| picked.is_none_or(|r| r.kind != ContextKind::Artist));
    info!(
        target: "spotify",
        rung,
        q = query_str,
        types,
        hit,
        picked_name = picked.map(|r| r.name.as_str()),
        picked_kind = picked.map(|r| r.kind.as_str()),
        picked_uri = picked.map(|r| r.uri.as_str()),
        phonetic,
        top_artist,
        "spotify search attempt"
    );
}

/// Resolve a parsed search response into a single pick using the
/// structured-field cascade (design Decision 4 + add-spotify-podcasts D1):
///
/// 1. `track` field → top track.
/// 2. `album` field → top album.
/// 3. `show` field → top show (podcast).
/// 4. `genre` / `year` field → top album, else top track.
/// 5. `playlist` field → Spotify-owned playlist (else top
///    playlist by any owner).
/// 6. `artist`-only or no fields → fallback heuristic
///    (artist-exact → artist sound-alike → Spotify-owned playlist → top album →
///    fallback playlist).
fn resolve_outcome(parsed: SearchResponse, q: &StructuredQuery) -> SearchOutcome {
    let tracks: Vec<RawTrack> = parsed
        .tracks
        .map(|t| t.items.into_iter().flatten().collect())
        .unwrap_or_default();
    let albums: Vec<RawAlbum> = parsed
        .albums
        .map(|a| a.items.into_iter().flatten().collect())
        .unwrap_or_default();
    let playlists: Vec<RawPlaylist> = parsed
        .playlists
        .map(|p| p.items.into_iter().flatten().collect())
        .unwrap_or_default();
    let artists: Vec<RawArtist> = parsed
        .artists
        .map(|a| a.items.into_iter().flatten().collect())
        .unwrap_or_default();
    let shows: Vec<RawShow> = parsed
        .shows
        .map(|s| s.items.into_iter().flatten().collect())
        .unwrap_or_default();

    // 1. Track field set → top track.
    if has_value(&q.track) {
        if let Some(t) = tracks.first() {
            return SearchOutcome::Pick(SearchResult {
                fallback_context_uri: track_album_uri(t),
                ..SearchResult::new(t.uri.clone(), t.name.clone(), ContextKind::Track)
            });
        }
        return SearchOutcome::Empty;
    }

    // 2. Album field set → top album.
    if has_value(&q.album) {
        if let Some(a) = albums.first() {
            return SearchOutcome::Pick(SearchResult::new(
                a.uri.clone(),
                a.name.clone(),
                ContextKind::Album,
            ));
        }
        return SearchOutcome::Empty;
    }

    // 3. Show field set → top show. Placed before genre/year and
    //    playlist so `show` short-circuits identically to `track` /
    //    `album` (per add-spotify-podcasts task 1.4).
    if has_value(&q.show) {
        if let Some(s) = shows.first() {
            return SearchOutcome::Pick(SearchResult::new(
                s.uri.clone(),
                s.name.clone(),
                ContextKind::Show,
            ));
        }
        return SearchOutcome::Empty;
    }

    // 4. Genre/year-only path: prefer top album, else top track
    //     (per spec scenario "User asks to play a genre or
    //     mood"). Routed *before* the playlist/legacy paths
    //     because genre/year intent is about content, not curated
    //     playlists.
    if !has_value(&q.artist)
        && !has_value(&q.playlist)
        && (has_value(&q.genre) || has_value(&q.year))
    {
        if let Some(a) = albums.first() {
            return SearchOutcome::Pick(SearchResult::new(
                a.uri.clone(),
                a.name.clone(),
                ContextKind::Album,
            ));
        }
        if let Some(t) = tracks.first() {
            return SearchOutcome::Pick(SearchResult {
                fallback_context_uri: track_album_uri(t),
                ..SearchResult::new(t.uri.clone(), t.name.clone(), ContextKind::Track)
            });
        }
        return SearchOutcome::Empty;
    }

    // 5. Playlist field set → Spotify-owned playlist preferred,
    //    else top playlist.
    if has_value(&q.playlist) {
        if let Some(p) = playlists
            .iter()
            .find(|p| p.owner.as_ref().is_some_and(|o| o.id == "spotify"))
        {
            return SearchOutcome::Pick(SearchResult::new(
                p.uri.clone(),
                p.name.clone(),
                ContextKind::Playlist,
            ));
        }
        if let Some(p) = playlists.first() {
            return SearchOutcome::Pick(SearchResult::new(
                p.uri.clone(),
                p.name.clone(),
                ContextKind::Playlist,
            ));
        }
        return SearchOutcome::Empty;
    }

    // 6. Fallback heuristic. The artist-exact-match shortcut uses
    //    either the `artist` field or the freeform `query` (which
    //    is what callers pre-migration pass in).
    let label = q
        .artist
        .as_deref()
        .or(q.query.as_deref())
        .unwrap_or("")
        .trim();
    let normalised_q = normalise_for_match(label);
    if !normalised_q.is_empty() {
        // Strict: an exact match on ANY returned artist wins over a
        // sound-alike, however popular (search-improvements/16).
        if let Some(a) = artists
            .iter()
            .find(|a| normalise_for_match(&a.name) == normalised_q)
        {
            return SearchOutcome::Pick(SearchResult::new(
                a.uri.clone(),
                a.name.clone(),
                ContextKind::Artist,
            ));
        }
        // No exact hit on an artist request: the most popular Double
        // Metaphone sound-alike ("love cat" → Luvcat). Voice has no
        // spelling, so ASR's guess rarely matches the artist's; the caller
        // names the pick aloud. Artist requests only — a freeform `query`
        // ("jazz") must not swap its playlist for a sound-alike ("Yes").
        // Ties go to the earlier Spotify rank (popularity may be absent).
        let q_keys = if has_value(&q.artist) {
            phonetic_keys(&normalised_q)
        } else {
            Vec::new()
        };
        if let Some((_, a)) = artists
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                let keys = phonetic_keys(&normalise_for_match(&a.name));
                keys.iter().any(|k| q_keys.contains(k))
            })
            .max_by_key(|(i, a)| (a.popularity.unwrap_or(0), std::cmp::Reverse(*i)))
        {
            return SearchOutcome::PhoneticArtist(SearchResult::new(
                a.uri.clone(),
                a.name.clone(),
                ContextKind::Artist,
            ));
        }
    }
    if let Some(p) = playlists
        .iter()
        .find(|p| p.owner.as_ref().is_some_and(|o| o.id == "spotify"))
    {
        return SearchOutcome::Pick(SearchResult::new(
            p.uri.clone(),
            p.name.clone(),
            ContextKind::Playlist,
        ));
    }
    if let Some(a) = albums.first() {
        return SearchOutcome::Pick(SearchResult::new(
            a.uri.clone(),
            a.name.clone(),
            ContextKind::Album,
        ));
    }
    if let Some(p) = playlists.first() {
        return SearchOutcome::Pick(SearchResult::new(
            p.uri.clone(),
            p.name.clone(),
            ContextKind::Playlist,
        ));
    }

    SearchOutcome::Empty
}

/// Lowercase + drop non-alphanumerics. Used to compare a user's
/// query against an artist's canonical name. Handles the obvious
/// variants: case ("Blur" vs "blur"), hyphens ("a-ha" vs "aha"),
/// apostrophes ("women's hour" vs "womens hour"), spaces inside
/// multi-word names. Exact-after-normalisation is intentionally
/// strict — a partial match like "blue" vs "Blur" is NOT a hit,
/// because we'd rather fall through to the LLM rerank than guess.
fn normalise_for_match(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

fn has_value(field: &Option<String>) -> bool {
    field.as_deref().is_some_and(|s| !s.trim().is_empty())
}

/// Build the Spotify search URL's `q=` blob + the `type=` list from a
/// [`StructuredQuery`]. Field values containing whitespace are quoted
/// (per Spotify's docs); the type is derived from the dominant field
/// (see [`SpotifyClient::search_structured`] for the cascade).
///
/// Returned types use Spotify's comma-separated form ("track" vs
/// "track,album"). The URL encoding is applied by the caller.
fn build_search_query(q: &StructuredQuery) -> (String, &'static str) {
    fn trimmed(v: &Option<String>) -> Option<&str> {
        v.as_deref().map(str::trim).filter(|s| !s.is_empty())
    }
    fn push_field(parts: &mut Vec<String>, name: &str, value: &Option<String>) {
        if let Some(v) = trimmed(value) {
            parts.push(format!("{}:{}", name, quote_if_needed(v)));
        }
    }

    // Show is a bare-query type (Spotify has no `show:` field filter)
    // and short-circuits the cascade after track/album. When `show` is
    // dominant, return just the show name so a stray `playlist` /
    // `artist` / `genre` / `year` on the same StructuredQuery doesn't
    // garble the `q=` blob that Spotify will run against `type=show`.
    if !has_value(&q.track) && !has_value(&q.album) {
        if let Some(v) = trimmed(&q.show) {
            return (v.to_string(), "show");
        }
    }

    let mut parts: Vec<String> = Vec::new();
    push_field(&mut parts, "track", &q.track);
    push_field(&mut parts, "album", &q.album);

    // `artist:` field filter is only useful when combined with
    // `track:` or `album:`. Spec's artist-only scenario (`play the
    // Beatles on Spotify`) wants a bare `q=the Beatles` against
    // `type=artist,album,playlist` so Spotify's relevance picks the
    // artist by name. The legacy heuristic then exact-matches.
    let artist_with_other = has_value(&q.track) || has_value(&q.album);
    if artist_with_other {
        push_field(&mut parts, "artist", &q.artist);
    } else if let Some(v) = trimmed(&q.artist) {
        parts.push(v.to_string());
    }

    push_field(&mut parts, "genre", &q.genre);
    push_field(&mut parts, "year", &q.year);

    // `playlist:` isn't a documented Spotify field filter — pass the
    // playlist name as a bare query when we want playlist results.
    // (`show` is handled by the dominant-field short-circuit above.)
    if let Some(v) = trimmed(&q.playlist) {
        parts.push(v.to_string());
    }

    if parts.is_empty() {
        if let Some(v) = trimmed(&q.query) {
            parts.push(v.to_string());
        }
    }

    let types: &'static str = if has_value(&q.track) {
        "track"
    } else if has_value(&q.album) {
        "album"
    } else if has_value(&q.show) {
        "show"
    } else if has_value(&q.playlist) {
        "playlist"
    } else if has_value(&q.artist) {
        "artist,album,playlist"
    } else if has_value(&q.genre) || has_value(&q.year) {
        "track,album"
    } else {
        "artist,album,playlist"
    };

    (parts.join(" "), types)
}

/// Build the free-text fallback rung's `q=` blob (F6 —
/// `openspec/changes/spotify-search-fallback-ladder/`): the same fields
/// [`build_search_query`] would serialise, joined as plain words in the
/// same field-precedence order, with NO `field:` qualifiers and NO
/// quoting. Falls back to the freeform `query` field only when no
/// structured field is set (mirrors the structured builder's fallback).
///
/// MUST mirror [`build_search_query`]'s show short-circuit: when `show` is
/// dominant (no `track`/`album` set), the free-text rendering is the show
/// name ALONE, exactly like the structured `q=`. Without this, a
/// `StructuredQuery { show: Some("Hard Fork"), artist: Some(<stray
/// hallucinated field>), .. }` would render structured `q="Hard Fork"`
/// (show short-circuit) but free-text `q="Hard Fork <stray>"` (naively
/// joining every set field) — the mismatch would defeat the
/// skip-when-identical guard below, letting a broadened `type=show`
/// relevance search on a garbled query match a DIFFERENT show and play its
/// latest episode: a wrong-content state change on exactly the entity type
/// the podcast-marker requirement treats as high-stakes. Mirroring the
/// short-circuit here makes the two renderings identical for every
/// show-dominant query, so the skip-when-identical guard correctly
/// suppresses the ladder rather than ever sending a garbled show search.
fn build_freetext_query(q: &StructuredQuery) -> String {
    fn trimmed(v: &Option<String>) -> Option<&str> {
        v.as_deref().map(str::trim).filter(|s| !s.is_empty())
    }

    if !has_value(&q.track) && !has_value(&q.album) {
        if let Some(v) = trimmed(&q.show) {
            return v.to_string();
        }
    }

    // `show` is deliberately excluded here (beyond the short-circuit
    // above): [`build_search_query`] never includes `show` in its
    // non-short-circuited `parts` either — a `track`/`album` query with a
    // stray `show` field ignores `show` entirely, same as the structured
    // builder.
    let mut parts: Vec<&str> = Vec::new();
    for field in [
        &q.track,
        &q.album,
        &q.artist,
        &q.playlist,
        &q.genre,
        &q.year,
    ] {
        if let Some(v) = trimmed(field) {
            parts.push(v);
        }
    }
    if parts.is_empty() {
        if let Some(v) = trimmed(&q.query) {
            parts.push(v);
        }
    }
    parts.join(" ")
}

/// Wrap whitespace-containing values in `"..."` for Spotify's field-
/// filter syntax. Embedded double quotes are stripped (Spotify's
/// query parser doesn't document an escape sequence; the safest move
/// is to drop them rather than risk an unparseable `q=`). Single-
/// word values are passed bare since Spotify accepts both forms.
fn quote_if_needed(v: &str) -> String {
    if v.contains(char::is_whitespace) {
        format!("\"{}\"", v.replace('"', ""))
    } else {
        v.to_string()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, ResponseTemplate};

    use super::super::tests_common::{build_client, standard_search_setup};
    use super::super::{ContextKind, SearchOutcome, StructuredQuery};
    use super::SearchResponse;

    /// Real-shaped `type=track` search payload (trimmed of image/market
    /// noise): the track object nests a full `album` and an `artists` array.
    #[test]
    fn raw_track_keeps_nested_album_and_artists() {
        let resp: SearchResponse = serde_json::from_value(json!({
            "tracks": {"items": [{
                "uri": "spotify:track:5uvosCdMlFdTXhoazkTI5R",
                "name": "Riders on the Storm",
                "popularity": 79,
                "disc_number": 1, "explicit": false,
                "album": {
                    "album_type": "album", "total_tracks": 10,
                    "uri": "spotify:album:1JCLYzM3RJvyfBiFhbPTFP",
                    "name": "L.A. Woman",
                    "release_date": "1971-04-19",
                    "artists": [{"uri": "spotify:artist:22WZ7M8sxp5THdruNY3gXt",
                                 "name": "The Doors"}]
                },
                "artists": [{"uri": "spotify:artist:22WZ7M8sxp5THdruNY3gXt",
                             "name": "The Doors"}]
            }]},
            "albums": {"items": [{
                "uri": "spotify:album:1JCLYzM3RJvyfBiFhbPTFP",
                "name": "L.A. Woman", "popularity": 71,
                "artists": [{"uri": "spotify:artist:22WZ7M8sxp5THdruNY3gXt",
                             "name": "The Doors"}]
            }]}
        }))
        .expect("realistic payload deserialises");
        let t = resp
            .tracks
            .unwrap()
            .items
            .into_iter()
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(t.artists.len(), 1);
        assert_eq!(t.artists[0].name, "The Doors");
        assert_eq!(t.artists[0].uri, "spotify:artist:22WZ7M8sxp5THdruNY3gXt");
        let album = t.album.expect("track carries its album");
        assert_eq!(album.name, "L.A. Woman");
        assert_eq!(album.uri, "spotify:album:1JCLYzM3RJvyfBiFhbPTFP");
        let a = resp
            .albums
            .unwrap()
            .items
            .into_iter()
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(a.artists[0].name, "The Doors");
    }

    /// The inert direction: a response omitting `album`/`artists` entirely
    /// must still deserialise, so widening the structs cannot fail a search.
    #[test]
    fn raw_track_tolerates_missing_album_and_artists() {
        let resp: SearchResponse = serde_json::from_value(json!({
            "tracks": {"items": [
                {"uri": "spotify:track:BARE", "name": "Bare Track"}
            ]},
            "albums": {"items": [
                {"uri": "spotify:album:BARE", "name": "Bare Album", "popularity": null}
            ]}
        }))
        .expect("payload without album/artists still deserialises");
        let t = resp
            .tracks
            .unwrap()
            .items
            .into_iter()
            .next()
            .unwrap()
            .unwrap();
        assert!(t.artists.is_empty());
        assert!(t.album.is_none());
        assert!(resp
            .albums
            .unwrap()
            .items
            .into_iter()
            .next()
            .unwrap()
            .unwrap()
            .artists
            .is_empty());
    }

    #[tokio::test]
    async fn search_track_field_picks_top_track() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .and(query_param("type", "track"))
            .and(query_param(
                "q",
                "track:\"running up that hill\" artist:placebo",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "tracks": {"items": [
                    {"uri": "spotify:track:RUTH_PLACEBO",
                     "name": "Running Up That Hill (A Deal with God)"}
                ]}
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let q = StructuredQuery {
            track: Some("running up that hill".to_string()),
            artist: Some("placebo".to_string()),
            ..Default::default()
        };
        match client.search_structured(&q).await.expect("ok") {
            SearchOutcome::Pick(r) => {
                assert_eq!(r.kind, ContextKind::Track);
                assert_eq!(r.uri, "spotify:track:RUTH_PLACEBO");
            }
            other => panic!("expected Pick(Track), got {other:?}"),
        }
    }

    #[tokio::test]
    async fn search_album_field_picks_top_album() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .and(query_param("type", "album"))
            .and(query_param(
                "q",
                "album:\"white album\" artist:\"the beatles\"",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "albums": {"items": [
                    {"uri": "spotify:album:WHITE", "name": "The Beatles (White Album)"}
                ]}
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let q = StructuredQuery {
            album: Some("white album".to_string()),
            artist: Some("the beatles".to_string()),
            ..Default::default()
        };
        match client.search_structured(&q).await.expect("ok") {
            SearchOutcome::Pick(r) => {
                assert_eq!(r.kind, ContextKind::Album);
                assert_eq!(r.uri, "spotify:album:WHITE");
            }
            other => panic!("expected Pick(Album), got {other:?}"),
        }
    }

    #[tokio::test]
    async fn search_artist_only_uses_bare_query() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .and(query_param("type", "artist,album,playlist"))
            .and(query_param("q", "the Beatles"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "artists": {"items": [
                    {"uri": "spotify:artist:BEATLES", "name": "The Beatles"}
                ]},
                "albums": {"items": []},
                "playlists": {"items": []}
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let q = StructuredQuery {
            artist: Some("the Beatles".to_string()),
            ..Default::default()
        };
        match client.search_structured(&q).await.expect("ok") {
            SearchOutcome::Pick(r) => {
                assert_eq!(r.kind, ContextKind::Artist);
                assert_eq!(r.uri, "spotify:artist:BEATLES");
            }
            other => panic!("expected Pick(Artist), got {other:?}"),
        }
    }

    #[tokio::test]
    async fn search_playlist_field_prefers_spotify_owner() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .and(query_param("type", "playlist"))
            .and(query_param("q", "release radar"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "playlists": {"items": [
                    {"uri": "spotify:playlist:USER1", "name": "release radar mix",
                     "owner": {"id": "some_user"}},
                    {"uri": "spotify:playlist:OFFICIAL", "name": "Release Radar",
                     "owner": {"id": "spotify"}}
                ]}
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let q = StructuredQuery {
            playlist: Some("release radar".to_string()),
            ..Default::default()
        };
        match client.search_structured(&q).await.expect("ok") {
            SearchOutcome::Pick(r) => {
                assert_eq!(r.kind, ContextKind::Playlist);
                assert_eq!(r.uri, "spotify:playlist:OFFICIAL");
            }
            other => panic!("expected Pick(Playlist), got {other:?}"),
        }
    }

    /// CHARACTERISATION (`.scratch/search-improvements/13-spotify-response-model.md`
    /// sub-item 2). Pins today's "play my Release Radar" resolution, including
    /// the uncomfortable part: it runs over **public search**, not the user's
    /// library — the client has no `/v1/me/playlists` endpoint at all. So the
    /// listener's OWN playlist of that name is ignored in favour of whichever
    /// `owner.id == "spotify"` result ranks first, even when that is a
    /// same-named playlist belonging to someone else entirely.
    ///
    /// This is spec-conformant, not a defect: `openspec/specs/spotify-playback/spec.md`
    /// §"User asks to play a named playlist" says "picks the top playlist owned
    /// by `spotify` (else the top playlist by any owner)". Changing it needs
    /// auth-scoped library endpoints and is its own slice. Do not "fix" this
    /// test — if the strategy changes, that is a spec change first.
    #[tokio::test]
    async fn search_playlist_resolves_via_public_search_not_user_library() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .and(query_param("type", "playlist"))
            .and(query_param("q", "release radar"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "playlists": {"items": [
                    // The listener's own Release Radar, ranked first.
                    {"uri": "spotify:playlist:MINE", "name": "Release Radar",
                     "owner": {"id": "mazda"}},
                    // A stranger's identically-named playlist that happens to
                    // sit under the `spotify` account.
                    {"uri": "spotify:playlist:SOMEONE_ELSES", "name": "Release Radar",
                     "owner": {"id": "spotify"}}
                ]}
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let q = StructuredQuery {
            playlist: Some("release radar".to_string()),
            ..Default::default()
        };
        match client.search_structured(&q).await.expect("ok") {
            SearchOutcome::Pick(r) => {
                assert_eq!(r.kind, ContextKind::Playlist);
                // NOT `spotify:playlist:MINE` — owner `spotify` beats rank,
                // and personalisation is not consulted.
                assert_eq!(r.uri, "spotify:playlist:SOMEONE_ELSES");
            }
            other => panic!("expected Pick(Playlist), got {other:?}"),
        }
    }

    #[tokio::test]
    async fn search_genre_and_year_picks_top_album_over_playlist() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .and(query_param("type", "track,album"))
            .and(query_param("q", "genre:jazz year:1960-1969"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "playlists": {"items": [
                    {"uri": "spotify:playlist:OFFICIAL_JAZZ", "name": "Best Jazz",
                     "owner": {"id": "spotify"}}
                ]},
                "albums": {"items": [
                    {"uri": "spotify:album:JAZZ60S", "name": "Kind of Blue"}
                ]},
                "tracks": {"items": [
                    {"uri": "spotify:track:ANY", "name": "Some Jazz Track"}
                ]}
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let q = StructuredQuery {
            genre: Some("jazz".to_string()),
            year: Some("1960-1969".to_string()),
            ..Default::default()
        };
        match client.search_structured(&q).await.expect("ok") {
            SearchOutcome::Pick(r) => {
                assert_eq!(r.kind, ContextKind::Album);
                assert_eq!(r.uri, "spotify:album:JAZZ60S");
            }
            other => panic!("expected Pick(Album), got {other:?}"),
        }
    }

    #[tokio::test]
    async fn search_genre_only_falls_back_to_top_track_when_no_album() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .and(query_param("type", "track,album"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "albums": {"items": []},
                "tracks": {"items": [
                    {"uri": "spotify:track:TOPJAZZ", "name": "Top Jazz Track"}
                ]}
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let q = StructuredQuery {
            genre: Some("jazz".to_string()),
            ..Default::default()
        };
        match client.search_structured(&q).await.expect("ok") {
            SearchOutcome::Pick(r) => {
                assert_eq!(r.kind, ContextKind::Track);
                assert_eq!(r.uri, "spotify:track:TOPJAZZ");
            }
            other => panic!("expected Pick(Track), got {other:?}"),
        }
    }

    #[tokio::test]
    async fn search_explicit_album_marker_picks_top_album() {
        // Spec scenario `Explicit album marker — "play the X album on Spotify"`:
        // utterance "Hey jarvis play the Sam's Town Album on Spotify" → the
        // LLM emits `album="Sam's Town"` (marker noun stripped, original
        // case preserved). The structured search must build
        // `q=album:"Sam's Town"&type=album` and resolve to the top album.
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .and(query_param("type", "album"))
            .and(query_param("q", "album:\"Sam's Town\""))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "albums": {"items": [
                    {"uri": "spotify:album:SAMS_TOWN", "name": "Sam's Town"}
                ]}
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let q = StructuredQuery {
            album: Some("Sam's Town".to_string()),
            ..Default::default()
        };
        match client.search_structured(&q).await.expect("ok") {
            SearchOutcome::Pick(r) => {
                assert_eq!(r.kind, ContextKind::Album);
                assert_eq!(r.uri, "spotify:album:SAMS_TOWN");
            }
            other => panic!("expected Pick(Album), got {other:?}"),
        }
    }

    #[tokio::test]
    async fn search_explicit_playlist_marker_picks_top_playlist() {
        // Spec scenario `Explicit playlist marker — "play the X playlist on Spotify"`:
        // utterance "play the 'best of the Killers' playlist on Spotify" →
        // LLM emits `playlist="best of the Killers"` (marker noun stripped,
        // original case preserved). Spotify's `playlist:` filter isn't
        // documented, so the search builder emits a bare
        // `q=best of the Killers&type=playlist`. Resolver prefers the
        // Spotify-owned playlist when present.
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .and(query_param("type", "playlist"))
            .and(query_param("q", "best of the Killers"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "playlists": {"items": [
                    {"uri": "spotify:playlist:USER1", "name": "best of the killers (mine)",
                     "owner": {"id": "some_user"}},
                    {"uri": "spotify:playlist:OFFICIAL", "name": "This Is The Killers",
                     "owner": {"id": "spotify"}}
                ]}
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let q = StructuredQuery {
            playlist: Some("best of the Killers".to_string()),
            ..Default::default()
        };
        match client.search_structured(&q).await.expect("ok") {
            SearchOutcome::Pick(r) => {
                assert_eq!(r.kind, ContextKind::Playlist);
                assert_eq!(r.uri, "spotify:playlist:OFFICIAL");
            }
            other => panic!("expected Pick(Playlist), got {other:?}"),
        }
    }

    #[tokio::test]
    async fn search_explicit_track_marker_picks_top_track() {
        // Spec scenario `Explicit track marker without the word "spotify"`:
        // utterance "play the track Wet Dream by Wet Leg" → LLM emits
        // `track="Wet Dream", artist="Wet Leg"`. Search builds
        // `q=track:"Wet Dream" artist:"Wet Leg"&type=track`.
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .and(query_param("type", "track"))
            .and(query_param("q", "track:\"Wet Dream\" artist:\"Wet Leg\""))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "tracks": {"items": [
                    {"uri": "spotify:track:WET_DREAM", "name": "Wet Dream"}
                ]}
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let q = StructuredQuery {
            track: Some("Wet Dream".to_string()),
            artist: Some("Wet Leg".to_string()),
            ..Default::default()
        };
        match client.search_structured(&q).await.expect("ok") {
            SearchOutcome::Pick(r) => {
                assert_eq!(r.kind, ContextKind::Track);
                assert_eq!(r.uri, "spotify:track:WET_DREAM");
            }
            other => panic!("expected Pick(Track), got {other:?}"),
        }
    }

    #[tokio::test]
    async fn search_freeform_fallback_uses_legacy_heuristic() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .and(query_param("type", "artist,album,playlist"))
            .and(query_param("q", "blur"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "artists": {"items": [
                    {"uri": "spotify:artist:BLUR", "name": "Blur", "popularity": 78}
                ]},
                "albums": {"items": [
                    {"uri": "spotify:album:ALB1", "name": "Blur: The Best Of"}
                ]},
                "playlists": {"items": [
                    {"uri": "spotify:playlist:PL1", "name": "90s BritPop",
                     "owner": {"id": "some_user"}}
                ]}
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        match client.search("blur").await.expect("ok") {
            SearchOutcome::Pick(r) => {
                assert_eq!(r.kind, ContextKind::Artist);
                assert_eq!(r.uri, "spotify:artist:BLUR");
            }
            other => panic!("expected Pick(Artist), got {other:?}"),
        }
    }

    #[tokio::test]
    async fn search_zero_results_with_field_returns_empty_outcome() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .and(query_param("type", "track"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "tracks": {"items": []}
            })))
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let q = StructuredQuery {
            track: Some("nonexistent xyzzy".to_string()),
            ..Default::default()
        };
        let outcome = client.search_structured(&q).await.expect("ok");
        assert_eq!(outcome, SearchOutcome::Empty);
    }

    #[tokio::test]
    async fn search_zero_results_returns_empty_outcome() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "artists": {"items": []},
                "albums": {"items": []},
                "playlists": {"items": []}
            })))
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let outcome = client.search("nonexistent xyzzy").await.expect("ok");
        assert_eq!(outcome, SearchOutcome::Empty);
    }

    // Build-search-query unit tests (no HTTP — pure function check).

    #[test]
    fn track_plus_artist_uses_field_filters_and_track_type() {
        let q = StructuredQuery {
            track: Some("running up that hill".to_string()),
            artist: Some("placebo".to_string()),
            ..Default::default()
        };
        let (qs, types) = super::build_search_query(&q);
        assert_eq!(qs, "track:\"running up that hill\" artist:placebo");
        assert_eq!(types, "track");
    }

    #[test]
    fn album_plus_artist_uses_field_filters_and_album_type() {
        let q = StructuredQuery {
            album: Some("white album".to_string()),
            artist: Some("the beatles".to_string()),
            ..Default::default()
        };
        let (qs, types) = super::build_search_query(&q);
        assert_eq!(qs, "album:\"white album\" artist:\"the beatles\"");
        assert_eq!(types, "album");
    }

    #[test]
    fn artist_only_emits_bare_query_with_full_type_set() {
        let q = StructuredQuery {
            artist: Some("the Beatles".to_string()),
            ..Default::default()
        };
        let (qs, types) = super::build_search_query(&q);
        assert_eq!(qs, "the Beatles");
        assert_eq!(types, "artist,album,playlist");
    }

    #[test]
    fn playlist_only_emits_bare_query_with_playlist_type() {
        let q = StructuredQuery {
            playlist: Some("release radar".to_string()),
            ..Default::default()
        };
        let (qs, types) = super::build_search_query(&q);
        assert_eq!(qs, "release radar");
        assert_eq!(types, "playlist");
    }

    #[test]
    fn genre_and_year_use_field_filters_and_track_album_type() {
        let q = StructuredQuery {
            genre: Some("jazz".to_string()),
            year: Some("1960-1969".to_string()),
            ..Default::default()
        };
        let (qs, types) = super::build_search_query(&q);
        assert_eq!(qs, "genre:jazz year:1960-1969");
        assert_eq!(types, "track,album");
    }

    #[test]
    fn freeform_only_emits_bare_query_with_full_type_set() {
        let q = StructuredQuery::from_query("that obscure thing");
        let (qs, types) = super::build_search_query(&q);
        assert_eq!(qs, "that obscure thing");
        assert_eq!(types, "artist,album,playlist");
    }

    #[test]
    fn whitespace_values_are_double_quoted_in_field_filters() {
        let q = StructuredQuery {
            track: Some("song name with spaces".to_string()),
            artist: Some("singleword".to_string()),
            ..Default::default()
        };
        let (qs, _) = super::build_search_query(&q);
        assert!(qs.contains("track:\"song name with spaces\""));
        assert!(qs.contains("artist:singleword"));
    }

    #[tokio::test]
    async fn search_show_field_picks_top_show() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .and(query_param("type", "show"))
            .and(query_param("q", "hard fork"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "shows": {"items": [{"uri": "spotify:show:HARD_FORK", "name": "Hard Fork"}]}
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let q = StructuredQuery {
            show: Some("hard fork".to_string()),
            ..Default::default()
        };
        match client.search_structured(&q).await.expect("ok") {
            SearchOutcome::Pick(r) => {
                assert_eq!(r.kind, ContextKind::Show);
                assert_eq!(r.uri, "spotify:show:HARD_FORK");
            }
            other => panic!("expected Pick(Show), got {other:?}"),
        }
    }

    #[test]
    fn show_only_emits_bare_query_with_show_type() {
        let q = StructuredQuery {
            show: Some("hard fork".to_string()),
            ..Default::default()
        };
        let (qs, types) = super::build_search_query(&q);
        assert_eq!(qs, "hard fork");
        assert_eq!(types, "show");
    }

    #[test]
    fn freeform_fallback_does_not_include_show_in_type() {
        let q = StructuredQuery::from_query("that obscure thing");
        let (_qs, types) = super::build_search_query(&q);
        assert_eq!(types, "artist,album,playlist");
    }

    #[test]
    fn show_takes_precedence_over_query() {
        let q = StructuredQuery {
            show: Some("hard fork".to_string()),
            query: Some("foo".to_string()),
            ..Default::default()
        };
        let (qs, types) = super::build_search_query(&q);
        assert_eq!(types, "show");
        assert_eq!(qs, "hard fork");
    }

    #[test]
    fn show_short_circuits_playlist_and_artist_and_genre() {
        // Defensive guard: when the LLM mis-emits multiple fields, the
        // `show` dominant-field short-circuit must isolate the show name
        // so Spotify's `type=show` search isn't garbled with playlist /
        // artist / genre scraps. The cascade is track > album > show
        // (per task 1.4) so track + show OR album + show still picks
        // the higher field — only the show + lower-precedence combos
        // round-trip through the short-circuit.
        let q = StructuredQuery {
            show: Some("hard fork".to_string()),
            playlist: Some("daily mix".to_string()),
            artist: Some("kevin roose".to_string()),
            genre: Some("technology".to_string()),
            ..Default::default()
        };
        let (qs, types) = super::build_search_query(&q);
        assert_eq!(types, "show");
        assert_eq!(qs, "hard fork");
    }
}

#[cfg(test)]
#[path = "search_soundalike_tests.rs"]
mod soundalike_tests;
