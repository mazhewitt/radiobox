use reqwest::Method;
use serde::Deserialize;

use super::types::{ContextKind, SearchResult, SpotifyError};
use super::SpotifyClient;

#[derive(Deserialize, Debug)]
struct EpisodesPage {
    #[serde(default)]
    items: Vec<Option<RawEpisode>>,
}

#[derive(Deserialize, Debug)]
struct RawEpisode {
    uri: String,
    name: String,
    #[serde(default)]
    release_date: Option<String>,
    #[serde(default)]
    release_date_precision: Option<String>,
}

/// One episode of a show's `/v1/shows/{id}/episodes` page, in the
/// newest-first order Spotify returns. `release_date` is the raw Spotify
/// string (`YYYY-MM-DD` at day precision, `YYYY-MM` / `YYYY` at coarser
/// precision); `release_date_precision` is `"day"` / `"month"` / `"year"`.
/// Both are `Option` because Spotify may omit them on some catalogue
/// entries. See `add-spotify-episode-selector` design D2.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeMeta {
    pub uri: String,
    pub name: String,
    pub release_date: Option<String>,
    pub release_date_precision: Option<String>,
}

/// One page of episodes is enough for every spoken selector case
/// ("previous"/"next", recent ordinals, a few weeks of dates). 50 is
/// Spotify's per-page max. Deep back-catalogue is an honest miss this
/// slice (design D2).
pub(crate) const EPISODE_PAGE_LIMIT: usize = 50;

/// Extract the show ID from a `spotify:show:<id>` URI.
///
/// Returns `Some(id)` when the input has the exact `spotify:show:` prefix
/// followed by a non-empty id segment. Returns `None` for any other shape
/// (wrong prefix, empty id, garbage input).
pub fn show_id_from_uri(uri: &str) -> Option<&str> {
    let id = uri.strip_prefix("spotify:show:")?;
    if id.is_empty() {
        return None;
    }
    Some(id)
}

/// Direction for a relative ordinal selector, relative to the
/// currently-playing episode in the newest-first page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    /// "previous" / "before" — the *older* neighbour (index +1, since the
    /// page is newest-first).
    Prev,
    /// "next" / "after" — the *newer* neighbour (index −1).
    Next,
}

/// A classified episode selector token. The scoped LLM extracts the raw
/// token into `StructuredQuery.episode`; this is the deterministic
/// orchestrator-side classification (no LLM in the selection path). See
/// `add-spotify-episode-selector` design D1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EpisodeSelector {
    /// "previous"/"before"/"next"/"after" — resolved against the playing
    /// cursor.
    RelativeOrdinal(Direction),
    /// "first"/"second"/.../"latest" or a bare number — 1-based index into
    /// the newest-first page.
    AbsoluteOrdinal(usize),
    /// A relative-date token ("yesterday", "Monday", "last week") to be
    /// resolved via [`parse_relative_date`](super::episode_date::parse_relative_date).
    RelativeDate(String),
    /// Not a selector we understand — caller treats as "no selector"
    /// (default latest).
    Unrecognised,
}

/// Why an episode selector resolved to no playable episode. Each variant
/// maps to a specific spoken response in the skill layer (design D5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectErr {
    /// Absolute ordinal past the end of the page, or a relative step off
    /// either end.
    OutOfRange,
    /// A relative-ordinal selector ("previous"/"next") with no playing
    /// cursor (nothing playing, or the playing item isn't in the page).
    NothingPlaying,
    /// Date selection on a show whose `release_date_precision` is coarser
    /// than `day` (month/year only).
    CoarsePrecision,
    /// No episode released on or before the target date.
    NoEpisodeOnOrBeforeDate,
}

/// Map a word-number ("first".."tenth") to its 1-based ordinal.
fn word_ordinal(word: &str) -> Option<usize> {
    Some(match word {
        "first" => 1,
        "second" => 2,
        "third" => 3,
        "fourth" => 4,
        "fifth" => 5,
        "sixth" => 6,
        "seventh" => 7,
        "eighth" => 8,
        "ninth" => 9,
        "tenth" => 10,
        _ => return None,
    })
}

/// Classify a raw selector token deterministically. Order: relative
/// ordinals → "latest"/word-number/bare-number absolute ordinals →
/// relative-date forms → `Unrecognised`. Case-insensitive; trims
/// surrounding whitespace.
pub(crate) fn classify_episode_selector(token: &str) -> EpisodeSelector {
    let t = token.trim().to_ascii_lowercase();
    match t.as_str() {
        "previous" | "before" => return EpisodeSelector::RelativeOrdinal(Direction::Prev),
        "next" | "after" => return EpisodeSelector::RelativeOrdinal(Direction::Next),
        // "latest"/"newest" name position 0 → 1-based ordinal 1.
        "latest" | "newest" => return EpisodeSelector::AbsoluteOrdinal(1),
        _ => {}
    }
    if let Some(n) = word_ordinal(&t) {
        return EpisodeSelector::AbsoluteOrdinal(n);
    }
    if let Ok(n) = t.parse::<usize>() {
        if n >= 1 {
            return EpisodeSelector::AbsoluteOrdinal(n);
        }
        return EpisodeSelector::Unrecognised;
    }
    if super::episode_date::is_relative_date_token(&t) {
        return EpisodeSelector::RelativeDate(t);
    }
    EpisodeSelector::Unrecognised
}

/// True iff `precision` is coarser than day precision (month/year). `None`
/// precision is treated as fine enough — Spotify reports a full
/// `YYYY-MM-DD` `release_date` for day-precision episodes regardless.
fn precision_coarser_than_day(precision: Option<&str>) -> bool {
    matches!(precision, Some("month") | Some("year"))
}

/// Select an episode from a newest-first `list` given a classified
/// `selector`, the optional `playing_index` (the page index of the
/// currently-playing episode, read only on the relative-ordinal path),
/// and `today` (for relative-date resolution). Pure — all I/O is done by
/// the caller. See `add-spotify-episode-selector` tasks 3.1–3.3.
pub(crate) fn select_episode<'a>(
    list: &'a [EpisodeMeta],
    selector: &EpisodeSelector,
    playing_index: Option<usize>,
    today: chrono::NaiveDate,
) -> Result<&'a EpisodeMeta, SelectErr> {
    match selector {
        EpisodeSelector::RelativeOrdinal(dir) => {
            let idx = playing_index.ok_or(SelectErr::NothingPlaying)?;
            let target = match dir {
                // newest-first: older neighbour is +1, newer is −1.
                Direction::Prev => idx + 1,
                Direction::Next => idx.checked_sub(1).ok_or(SelectErr::OutOfRange)?,
            };
            list.get(target).ok_or(SelectErr::OutOfRange)
        }
        EpisodeSelector::AbsoluteOrdinal(n) => {
            let idx = n.checked_sub(1).ok_or(SelectErr::OutOfRange)?;
            list.get(idx).ok_or(SelectErr::OutOfRange)
        }
        EpisodeSelector::RelativeDate(token) => {
            // A single coarse-precision episode degrades the whole date
            // path to an honest error rather than a wrong guess (D4).
            if list
                .iter()
                .any(|e| precision_coarser_than_day(e.release_date_precision.as_deref()))
            {
                return Err(SelectErr::CoarsePrecision);
            }
            let target = super::episode_date::parse_relative_date(token, today)
                .ok_or(SelectErr::NoEpisodeOnOrBeforeDate)?;
            // Newest-first: the first episode whose release_date is on or
            // before the target is the nearest on-or-before.
            list.iter()
                .find(|e| {
                    e.release_date
                        .as_deref()
                        .and_then(parse_release_date)
                        .map(|d| d <= target)
                        .unwrap_or(false)
                })
                .ok_or(SelectErr::NoEpisodeOnOrBeforeDate)
        }
        // Unrecognised never reaches here in production (the caller treats
        // it as "no selector" → default latest); fall back to the newest
        // episode rather than erroring, keeping the function total.
        EpisodeSelector::Unrecognised => list.first().ok_or(SelectErr::OutOfRange),
    }
}

/// Parse a Spotify day-precision `release_date` (`YYYY-MM-DD`) into a
/// `NaiveDate`. Returns `None` for coarser/garbled values (the
/// coarse-precision guard above already rejects month/year shows).
fn parse_release_date(raw: &str) -> Option<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok()
}

impl SpotifyClient {
    /// Fetch a show's episodes page, newest-first.
    ///
    /// Calls `GET /v1/shows/{id}/episodes?limit={limit}` and returns the
    /// items as a newest-first `Vec<EpisodeMeta>` (Spotify's native order).
    ///
    /// Returns an empty `Vec` when the show has no episodes (empty `items`).
    /// Returns `Err(SpotifyError::Unreachable)` on 5xx or parse failure,
    /// `Err(SpotifyError::Rejected)` on other non-success statuses.
    pub async fn list_episodes(
        &self,
        show_id: &str,
        limit: usize,
    ) -> Result<Vec<EpisodeMeta>, SpotifyError> {
        let path = format!("/v1/shows/{}/episodes?limit={}", show_id, limit);
        let resp = self.api_request(Method::GET, &path, None).await?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if status.is_server_error() {
            return Err(SpotifyError::Unreachable(format!(
                "/shows/{}/episodes HTTP {}: {}",
                show_id, status, text
            )));
        }
        if !status.is_success() {
            return Err(SpotifyError::Rejected {
                status: status.as_u16(),
                body: text,
            });
        }
        let parsed: EpisodesPage = serde_json::from_str(&text)
            .map_err(|e| SpotifyError::Unreachable(format!("parse episodes: {}: {}", e, text)))?;
        Ok(parsed
            .items
            .into_iter()
            .flatten()
            .map(|ep| EpisodeMeta {
                uri: ep.uri,
                name: ep.name,
                release_date: ep.release_date,
                release_date_precision: ep.release_date_precision,
            })
            .collect())
    }

    /// Fetch the latest episode of a podcast show from Spotify.
    ///
    /// Thin wrapper over [`list_episodes`](Self::list_episodes) with
    /// `limit=1`: returns the first (newest) item as a `SearchResult`
    /// with `kind: ContextKind::Episode`, preserving the no-selector
    /// behaviour of `add-spotify-podcast-latest`.
    ///
    /// Returns `Ok(None)` when the show has no episodes (empty `items`).
    /// Returns `Err(SpotifyError::Unreachable)` on 5xx or parse failure.
    pub async fn latest_episode(
        &self,
        show_id: &str,
    ) -> Result<Option<SearchResult>, SpotifyError> {
        let episodes = self.list_episodes(show_id, 1).await?;
        Ok(episodes.into_iter().next().map(|ep| SearchResult {
            uri: ep.uri,
            name: ep.name,
            kind: ContextKind::Episode,
        }))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, ResponseTemplate};

    use super::super::tests_common::{build_client, standard_search_setup};
    use super::super::ContextKind;
    use super::show_id_from_uri;

    // ── show_id_from_uri unit tests (task 2.2) ──────────────────────────

    #[test]
    fn show_id_from_uri_valid() {
        assert_eq!(
            show_id_from_uri("spotify:show:5L9aXxRO2X3iSJjvgFhEsa"),
            Some("5L9aXxRO2X3iSJjvgFhEsa")
        );
    }

    #[test]
    fn show_id_from_uri_wrong_type_returns_none() {
        assert_eq!(show_id_from_uri("spotify:album:X"), None);
    }

    #[test]
    fn show_id_from_uri_garbage_returns_none() {
        assert_eq!(show_id_from_uri("garbage"), None);
    }

    #[test]
    fn show_id_from_uri_empty_id_returns_none() {
        assert_eq!(show_id_from_uri("spotify:show:"), None);
    }

    #[test]
    fn show_id_from_uri_episode_uri_returns_none() {
        assert_eq!(show_id_from_uri("spotify:episode:abc"), None);
    }

    // ── latest_episode HTTP tests (tasks 2.3 + 2.4) ──────────────────────

    #[tokio::test]
    async fn latest_episode_one_item_returns_some_with_episode_kind() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/SHOWID/episodes"))
            .and(query_param("limit", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": [
                    {
                        "uri": "spotify:episode:EP1",
                        "name": "Episode 1: The Beginning"
                    }
                ]
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let result = client
            .latest_episode("SHOWID")
            .await
            .expect("should succeed");
        let ep = result.expect("should be Some");
        assert_eq!(ep.uri, "spotify:episode:EP1");
        assert_eq!(ep.name, "Episode 1: The Beginning");
        assert_eq!(ep.kind, ContextKind::Episode);
    }

    #[tokio::test]
    async fn latest_episode_empty_items_returns_ok_none() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/SHOWID/episodes"))
            .and(query_param("limit", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": []
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let result = client
            .latest_episode("SHOWID")
            .await
            .expect("should succeed");
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn latest_episode_5xx_returns_unreachable() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/SHOWID/episodes"))
            .and(query_param("limit", "1"))
            .respond_with(ResponseTemplate::new(503).set_body_string("Service Unavailable"))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let err = client
            .latest_episode("SHOWID")
            .await
            .expect_err("should fail");
        assert!(
            matches!(err, super::SpotifyError::Unreachable(_)),
            "expected Unreachable, got {err:?}"
        );
    }

    #[tokio::test]
    async fn latest_episode_malformed_body_returns_unreachable() {
        // Parse failure (200 with a body that doesn't match the page
        // shape) maps to Unreachable, mirroring search.rs. Guards the
        // doc-comment promise on the parse path.
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/SHOWID/episodes"))
            .and(query_param("limit", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": "not-an-array"
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let err = client
            .latest_episode("SHOWID")
            .await
            .expect_err("should fail");
        assert!(
            matches!(err, super::SpotifyError::Unreachable(_)),
            "expected Unreachable, got {err:?}"
        );
    }

    #[tokio::test]
    async fn latest_episode_4xx_returns_rejected() {
        // Non-5xx, non-success (e.g. 403 scope error) maps to Rejected,
        // not Unreachable — the standard search.rs/playback.rs contract.
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/SHOWID/episodes"))
            .and(query_param("limit", "1"))
            .respond_with(ResponseTemplate::new(403).set_body_string("Forbidden"))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let err = client
            .latest_episode("SHOWID")
            .await
            .expect_err("should fail");
        assert!(
            matches!(err, super::SpotifyError::Rejected { status: 403, .. }),
            "expected Rejected 403, got {err:?}"
        );
    }

    // ── list_episodes HTTP tests (task 1.3) ─────────────────────────────

    #[tokio::test]
    async fn list_episodes_maps_release_date_and_precision_newest_first() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/SHOWID/episodes"))
            .and(query_param("limit", "50"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": [
                    {
                        "uri": "spotify:episode:E5",
                        "name": "Ep 5",
                        "release_date": "2026-05-30",
                        "release_date_precision": "day"
                    },
                    {
                        "uri": "spotify:episode:E4",
                        "name": "Ep 4",
                        "release_date": "2026-05-28",
                        "release_date_precision": "day"
                    }
                ]
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let eps = client
            .list_episodes("SHOWID", 50)
            .await
            .expect("should succeed");
        assert_eq!(eps.len(), 2);
        // Newest-first order preserved.
        assert_eq!(eps[0].uri, "spotify:episode:E5");
        assert_eq!(eps[0].release_date.as_deref(), Some("2026-05-30"));
        assert_eq!(eps[0].release_date_precision.as_deref(), Some("day"));
        assert_eq!(eps[1].uri, "spotify:episode:E4");
        assert_eq!(eps[1].release_date.as_deref(), Some("2026-05-28"));
    }

    #[tokio::test]
    async fn list_episodes_empty_items_returns_empty_vec() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/SHOWID/episodes"))
            .and(query_param("limit", "50"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "items": [] })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let eps = client
            .list_episodes("SHOWID", 50)
            .await
            .expect("should succeed");
        assert!(eps.is_empty());
    }

    #[tokio::test]
    async fn list_episodes_missing_release_fields_become_none() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/SHOWID/episodes"))
            .and(query_param("limit", "50"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": [{ "uri": "spotify:episode:E1", "name": "Ep 1" }]
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let eps = client
            .list_episodes("SHOWID", 50)
            .await
            .expect("should succeed");
        assert_eq!(eps.len(), 1);
        assert!(eps[0].release_date.is_none());
        assert!(eps[0].release_date_precision.is_none());
    }

    #[tokio::test]
    async fn list_episodes_5xx_returns_unreachable() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/SHOWID/episodes"))
            .and(query_param("limit", "50"))
            .respond_with(ResponseTemplate::new(503).set_body_string("Service Unavailable"))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let err = client
            .list_episodes("SHOWID", 50)
            .await
            .expect_err("should fail");
        assert!(
            matches!(err, super::SpotifyError::Unreachable(_)),
            "expected Unreachable, got {err:?}"
        );
    }

    // ── expand_show_to_latest_episode tests (tasks 4.2 + 4.3) ──────────────

    /// Task 4.2: a Show pick → GET /v1/shows/{id}/episodes is called → helper
    /// returns the EPISODE SearchResult (uri spotify:episode:..., kind Episode).
    #[tokio::test]
    async fn expand_show_returns_latest_episode_on_success() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/HARDFORK/episodes"))
            .and(query_param("limit", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": [{"uri": "spotify:episode:LATEST", "name": "Latest Ep"}]
            })))
            .expect(1)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let show_pick = super::super::SearchResult {
            uri: "spotify:show:HARDFORK".into(),
            name: "Hard Fork".into(),
            kind: ContextKind::Show,
        };
        let result =
            crate::skills::spotify::episodes::expand_show_to_latest_episode(&client, show_pick).await;
        assert_eq!(result.uri, "spotify:episode:LATEST");
        assert_eq!(result.name, "Latest Ep");
        assert_eq!(result.kind, ContextKind::Episode);
    }

    /// Task 4.3a: episodes lookup 5xx → helper returns the original Show pick
    /// unchanged (kind still Show, uri still spotify:show:...).
    #[tokio::test]
    async fn expand_show_falls_back_on_5xx() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/HARDFORK/episodes"))
            .and(query_param("limit", "1"))
            .respond_with(ResponseTemplate::new(503).set_body_string("Service Unavailable"))
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let show_pick = super::super::SearchResult {
            uri: "spotify:show:HARDFORK".into(),
            name: "Hard Fork".into(),
            kind: ContextKind::Show,
        };
        let result =
            crate::skills::spotify::episodes::expand_show_to_latest_episode(&client, show_pick).await;
        assert_eq!(result.uri, "spotify:show:HARDFORK");
        assert_eq!(result.kind, ContextKind::Show);
    }

    /// Task 4.3b: empty items → helper returns the original Show pick unchanged.
    #[tokio::test]
    async fn expand_show_falls_back_on_empty_items() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/HARDFORK/episodes"))
            .and(query_param("limit", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"items": []})))
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let show_pick = super::super::SearchResult {
            uri: "spotify:show:HARDFORK".into(),
            name: "Hard Fork".into(),
            kind: ContextKind::Show,
        };
        let result =
            crate::skills::spotify::episodes::expand_show_to_latest_episode(&client, show_pick).await;
        assert_eq!(result.uri, "spotify:show:HARDFORK");
        assert_eq!(result.kind, ContextKind::Show);
    }

    /// Passthrough test: a non-Show pick (Album) passes through without any HTTP
    /// call — no episodes mock mounted, helper must return unchanged.
    #[tokio::test]
    async fn expand_show_passthrough_for_non_show_kind() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        // No episodes mock mounted — if the helper calls /v1/shows/.../episodes
        // the test will panic or fail because wiremock returns 500 by default.
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let album_pick = super::super::SearchResult {
            uri: "spotify:album:SOMEALBUM".into(),
            name: "Some Album".into(),
            kind: ContextKind::Album,
        };
        let result =
            crate::skills::spotify::episodes::expand_show_to_latest_episode(&client, album_pick).await;
        assert_eq!(result.uri, "spotify:album:SOMEALBUM");
        assert_eq!(result.kind, ContextKind::Album);
    }

    // ── resolve_show_episode_pick wiremock matrix (task 4.3) ────────────
    //
    // resolve_show_episode_pick is the genuinely-shared show→episode
    // resolution both Spotify entry points reach through resolve_and_play
    // (the regex-claim play_spotify_handler and the aggregator
    // dispatch_play_spotify), so exercising it once covers both paths
    // identically — mirroring how add-spotify-podcast-latest tested the
    // shared expand helper rather than each wrapper. `today` is injected
    // for a deterministic relative-date assertion.

    use chrono::NaiveDate as TestDate;

    fn show_pick() -> super::super::SearchResult {
        super::super::SearchResult {
            uri: "spotify:show:HARDFORK".into(),
            name: "Hard Fork".into(),
            kind: ContextKind::Show,
        }
    }

    fn five_episode_page() -> serde_json::Value {
        json!({"items": [
            {"uri": "spotify:episode:E5", "name": "Ep 5", "release_date": "2026-05-30", "release_date_precision": "day"},
            {"uri": "spotify:episode:E4", "name": "Ep 4", "release_date": "2026-05-28", "release_date_precision": "day"},
            {"uri": "spotify:episode:E3", "name": "Ep 3", "release_date": "2026-05-25", "release_date_precision": "day"},
            {"uri": "spotify:episode:E2", "name": "Ep 2", "release_date": "2026-05-20", "release_date_precision": "day"},
            {"uri": "spotify:episode:E1", "name": "Ep 1", "release_date": "2026-05-10", "release_date_precision": "day"}
        ]})
    }

    #[tokio::test]
    async fn pick_previous_with_cursor_selects_older_neighbour() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/HARDFORK/episodes"))
            .and(query_param("limit", "50"))
            .respond_with(ResponseTemplate::new(200).set_body_json(five_episode_page()))
            .mount(&api)
            .await;
        // E4 is playing → index 1 → "previous" = E3 (index 2). Assert the
        // episode `additional_types` param so a refactor can't silently drop
        // it (which would make every podcast cursor read return nothing).
        Mock::given(method("GET"))
            .and(path("/v1/me/player/currently-playing"))
            .and(query_param("additional_types", "episode"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "item": {"uri": "spotify:episode:E4", "name": "Ep 4"}
            })))
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let got = crate::skills::spotify::episodes::resolve_show_episode_pick(
            &client,
            show_pick(),
            Some("previous"),
            TestDate::from_ymd_opt(2026, 5, 31).unwrap(),
        )
        .await
        .expect("should resolve");
        assert_eq!(got.uri, "spotify:episode:E3");
        assert_eq!(got.kind, ContextKind::Episode);
    }

    #[tokio::test]
    async fn pick_second_indexes_one_based_newest_first() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/HARDFORK/episodes"))
            .and(query_param("limit", "50"))
            .respond_with(ResponseTemplate::new(200).set_body_json(five_episode_page()))
            .mount(&api)
            .await;
        // Absolute ordinal must NOT read currently-playing — no mock for it.
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let got = crate::skills::spotify::episodes::resolve_show_episode_pick(
            &client,
            show_pick(),
            Some("second"),
            TestDate::from_ymd_opt(2026, 5, 31).unwrap(),
        )
        .await
        .expect("should resolve");
        assert_eq!(got.uri, "spotify:episode:E4");
    }

    #[tokio::test]
    async fn pick_yesterday_matches_release_date() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/HARDFORK/episodes"))
            .and(query_param("limit", "50"))
            .respond_with(ResponseTemplate::new(200).set_body_json(five_episode_page()))
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        // today 2026-05-31 → yesterday 2026-05-30 → E5.
        let got = crate::skills::spotify::episodes::resolve_show_episode_pick(
            &client,
            show_pick(),
            Some("yesterday"),
            TestDate::from_ymd_opt(2026, 5, 31).unwrap(),
        )
        .await
        .expect("should resolve");
        assert_eq!(got.uri, "spotify:episode:E5");
    }

    #[tokio::test]
    async fn pick_out_of_range_ordinal_is_not_found() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/HARDFORK/episodes"))
            .and(query_param("limit", "50"))
            .respond_with(ResponseTemplate::new(200).set_body_json(five_episode_page()))
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let err = crate::skills::spotify::episodes::resolve_show_episode_pick(
            &client,
            show_pick(),
            Some("99"),
            TestDate::from_ymd_opt(2026, 5, 31).unwrap(),
        )
        .await
        .expect_err("out-of-range selector should miss");
        assert_eq!(err, crate::skills::spotify::episodes::SelectorMiss::NotFound);
    }

    #[tokio::test]
    async fn pick_no_selector_never_reads_currently_playing() {
        // Spec (spotify-playback): with no `episode` selector the orchestrator
        // SHALL NOT read currently-playing and SHALL NOT parse a date — it
        // keeps the latest-episode default. Mount currently-playing with
        // `.expect(0)` so a stray read fails the test.
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/HARDFORK/episodes"))
            .and(query_param("limit", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": [{"uri": "spotify:episode:LATEST", "name": "Latest"}]
            })))
            .mount(&api)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/me/player/currently-playing"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "item": {"uri": "spotify:episode:WHATEVER", "name": "x"}
            })))
            .expect(0)
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let got = crate::skills::spotify::episodes::resolve_show_episode_pick(
            &client,
            show_pick(),
            None,
            TestDate::from_ymd_opt(2026, 5, 31).unwrap(),
        )
        .await
        .expect("no-selector path resolves the latest episode");
        // Default-latest path fetched limit=1 and took position 0.
        assert_eq!(got.uri, "spotify:episode:LATEST");
        assert_eq!(got.kind, ContextKind::Episode);
    }

    #[tokio::test]
    async fn pick_empty_page_falls_back_to_show_context() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/HARDFORK/episodes"))
            .and(query_param("limit", "50"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"items": []})))
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        // Selector present, but no episodes → show-context fallback (play
        // still starts via the show pick), NOT a spoken miss.
        let got = crate::skills::spotify::episodes::resolve_show_episode_pick(
            &client,
            show_pick(),
            Some("previous"),
            TestDate::from_ymd_opt(2026, 5, 31).unwrap(),
        )
        .await
        .expect("empty page falls back to show context");
        assert_eq!(got.uri, "spotify:show:HARDFORK");
        assert_eq!(got.kind, ContextKind::Show);
    }

    // ── classify_episode_selector unit tests (task 2.3) ─────────────────

    use super::{
        classify_episode_selector, select_episode, Direction, EpisodeMeta, EpisodeSelector,
        SelectErr,
    };
    use chrono::NaiveDate;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn classify_relative_ordinals() {
        assert_eq!(
            classify_episode_selector("previous"),
            EpisodeSelector::RelativeOrdinal(Direction::Prev)
        );
        assert_eq!(
            classify_episode_selector("before"),
            EpisodeSelector::RelativeOrdinal(Direction::Prev)
        );
        assert_eq!(
            classify_episode_selector("Next"),
            EpisodeSelector::RelativeOrdinal(Direction::Next)
        );
        assert_eq!(
            classify_episode_selector("after"),
            EpisodeSelector::RelativeOrdinal(Direction::Next)
        );
    }

    #[test]
    fn classify_absolute_ordinals_word_and_digit() {
        assert_eq!(
            classify_episode_selector("first"),
            EpisodeSelector::AbsoluteOrdinal(1)
        );
        assert_eq!(
            classify_episode_selector("second"),
            EpisodeSelector::AbsoluteOrdinal(2)
        );
        assert_eq!(
            classify_episode_selector("tenth"),
            EpisodeSelector::AbsoluteOrdinal(10)
        );
        // "latest"/"newest" name position 0 → ordinal 1.
        assert_eq!(
            classify_episode_selector("latest"),
            EpisodeSelector::AbsoluteOrdinal(1)
        );
        // bare number
        assert_eq!(
            classify_episode_selector("5"),
            EpisodeSelector::AbsoluteOrdinal(5)
        );
    }

    #[test]
    fn classify_zero_and_filler_are_unrecognised() {
        assert_eq!(
            classify_episode_selector("0"),
            EpisodeSelector::Unrecognised
        );
        assert_eq!(
            classify_episode_selector("the"),
            EpisodeSelector::Unrecognised
        );
    }

    #[test]
    fn classify_date_tokens() {
        assert_eq!(
            classify_episode_selector("yesterday"),
            EpisodeSelector::RelativeDate("yesterday".into())
        );
        assert_eq!(
            classify_episode_selector("Monday"),
            EpisodeSelector::RelativeDate("monday".into())
        );
        assert_eq!(
            classify_episode_selector("last week"),
            EpisodeSelector::RelativeDate("last week".into())
        );
    }

    // ── select_episode table tests (tasks 2.3 + 3.4) ────────────────────

    fn ep(uri: &str, release_date: Option<&str>) -> EpisodeMeta {
        EpisodeMeta {
            uri: uri.into(),
            name: uri.into(),
            release_date: release_date.map(str::to_string),
            release_date_precision: release_date.map(|_| "day".to_string()),
        }
    }

    fn page() -> Vec<EpisodeMeta> {
        // Newest-first.
        vec![
            ep("spotify:episode:E5", Some("2026-05-30")),
            ep("spotify:episode:E4", Some("2026-05-28")),
            ep("spotify:episode:E3", Some("2026-05-25")),
            ep("spotify:episode:E2", Some("2026-05-20")),
            ep("spotify:episode:E1", Some("2026-05-10")),
        ]
    }

    #[test]
    fn previous_is_older_neighbour_plus_one() {
        // E4 playing at index 1 → "previous" = older = index 2 = E3.
        let list = page();
        let got = select_episode(
            &list,
            &EpisodeSelector::RelativeOrdinal(Direction::Prev),
            Some(1),
            day(2026, 5, 31),
        )
        .unwrap();
        assert_eq!(got.uri, "spotify:episode:E3");
    }

    #[test]
    fn next_is_newer_neighbour_minus_one() {
        // E4 playing at index 1 → "next" = newer = index 0 = E5.
        let list = page();
        let got = select_episode(
            &list,
            &EpisodeSelector::RelativeOrdinal(Direction::Next),
            Some(1),
            day(2026, 5, 31),
        )
        .unwrap();
        assert_eq!(got.uri, "spotify:episode:E5");
    }

    #[test]
    fn relative_ordinal_without_cursor_is_nothing_playing() {
        let list = page();
        let err = select_episode(
            &list,
            &EpisodeSelector::RelativeOrdinal(Direction::Prev),
            None,
            day(2026, 5, 31),
        )
        .unwrap_err();
        assert_eq!(err, SelectErr::NothingPlaying);
    }

    #[test]
    fn next_off_newest_end_is_out_of_range() {
        let list = page();
        // E5 playing at index 0 → "next" steps to -1 → OutOfRange.
        let err = select_episode(
            &list,
            &EpisodeSelector::RelativeOrdinal(Direction::Next),
            Some(0),
            day(2026, 5, 31),
        )
        .unwrap_err();
        assert_eq!(err, SelectErr::OutOfRange);
    }

    #[test]
    fn absolute_ordinal_indexes_one_based() {
        let list = page();
        let got = select_episode(
            &list,
            &EpisodeSelector::AbsoluteOrdinal(2),
            None,
            day(2026, 5, 31),
        )
        .unwrap();
        assert_eq!(got.uri, "spotify:episode:E4");
    }

    #[test]
    fn absolute_ordinal_over_range_is_out_of_range() {
        let list = page();
        let err = select_episode(
            &list,
            &EpisodeSelector::AbsoluteOrdinal(99),
            None,
            day(2026, 5, 31),
        )
        .unwrap_err();
        assert_eq!(err, SelectErr::OutOfRange);
    }

    #[test]
    fn relative_date_yesterday_nearest_on_or_before() {
        let list = page();
        // today 2026-05-31 → yesterday 2026-05-30 → E5 (released 05-30).
        let got = select_episode(
            &list,
            &EpisodeSelector::RelativeDate("yesterday".into()),
            None,
            day(2026, 5, 31),
        )
        .unwrap();
        assert_eq!(got.uri, "spotify:episode:E5");
    }

    #[test]
    fn relative_date_picks_nearest_on_or_before_not_exact() {
        let list = page();
        // Monday from Sunday 2026-05-31 → 2026-05-25 → E3 (exact 05-25).
        let got = select_episode(
            &list,
            &EpisodeSelector::RelativeDate("monday".into()),
            None,
            day(2026, 5, 31),
        )
        .unwrap();
        assert_eq!(got.uri, "spotify:episode:E3");
    }

    #[test]
    fn relative_date_with_no_episode_on_or_before_errs() {
        let list = page();
        // target far in the past, before E1 (2026-05-10).
        let err = select_episode(
            &list,
            &EpisodeSelector::RelativeDate("yesterday".into()),
            None,
            day(2026, 5, 5),
        )
        .unwrap_err();
        assert_eq!(err, SelectErr::NoEpisodeOnOrBeforeDate);
    }

    #[test]
    fn relative_date_coarse_precision_errs() {
        let mut list = page();
        list[0].release_date_precision = Some("month".into());
        let err = select_episode(
            &list,
            &EpisodeSelector::RelativeDate("yesterday".into()),
            None,
            day(2026, 5, 31),
        )
        .unwrap_err();
        assert_eq!(err, SelectErr::CoarsePrecision);
    }
}
