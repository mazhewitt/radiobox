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
            fallback_context_uri: Some(format!("spotify:show:{show_id}")),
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
            fallback_context_uri: None,
        };
        let result =
            crate::skills::spotify::episodes::expand_show_to_latest_episode(&client, show_pick)
                .await;
        assert_eq!(result.uri, "spotify:episode:LATEST");
        assert_eq!(result.name, "Latest Ep");
        assert_eq!(result.kind, ContextKind::Episode);
        assert_eq!(
            result.fallback_context_uri.as_deref(),
            Some("spotify:show:HARDFORK"),
            "the latest episode carries its show for the refused-play retry"
        );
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
            fallback_context_uri: None,
        };
        let result =
            crate::skills::spotify::episodes::expand_show_to_latest_episode(&client, show_pick)
                .await;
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
            fallback_context_uri: None,
        };
        let result =
            crate::skills::spotify::episodes::expand_show_to_latest_episode(&client, show_pick)
                .await;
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
            fallback_context_uri: None,
        };
        let result =
            crate::skills::spotify::episodes::expand_show_to_latest_episode(&client, album_pick)
                .await;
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
            fallback_context_uri: None,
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
        assert_eq!(
            got.fallback_context_uri.as_deref(),
            Some("spotify:show:HARDFORK"),
            "a selected episode carries its show for the refused-play retry"
        );
    }

    /// "older" is radio wording, not part of Spotify's selector
    /// vocabulary, so it must classify as "no selector" and play the
    /// latest episode exactly as it did before the selector was lifted
    /// into `episode_selector`. Only the `limit=1` latest lookup is
    /// mounted: if this took the relative-ordinal path it would request
    /// `limit=50` (unmocked → show-context fallback) and read
    /// currently-playing, and the assertion below would fail.
    #[tokio::test]
    async fn pick_older_is_not_a_spotify_selector_and_plays_latest() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/HARDFORK/episodes"))
            .and(query_param("limit", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"items": [
                {"uri": "spotify:episode:E5", "name": "Ep 5", "release_date": "2026-05-30", "release_date_precision": "day"}
            ]})))
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let got = crate::skills::spotify::episodes::resolve_show_episode_pick(
            &client,
            show_pick(),
            Some("older"),
            TestDate::from_ymd_opt(2026, 5, 31).unwrap(),
        )
        .await
        .expect("should resolve");
        assert_eq!(got.uri, "spotify:episode:E5");
        assert_eq!(got.kind, ContextKind::Episode);
    }

    /// The shared classifier grew `Topic(String)` for the BBC path
    /// (topic-and-list task 3.1). Spotify's spec is unchanged, so a
    /// topic-shaped token must still take the "no selector" default-latest
    /// path exactly as an unclassifiable token did before. Only the
    /// `limit=1` latest lookup is mounted: a selector path would request
    /// `limit=50` (unmocked → show-context fallback) and the assertion
    /// below would fail.
    // spec: episode-navigation/spotify-is-unaffected-by-resume-phrases
    #[tokio::test]
    async fn pick_topic_phrase_is_not_a_spotify_selector_and_plays_latest() {
        let (_dir, token_path, accounts, api) = standard_search_setup().await;
        Mock::given(method("GET"))
            .and(path("/v1/shows/HARDFORK/episodes"))
            .and(query_param("limit", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"items": [
                {"uri": "spotify:episode:E5", "name": "Ep 5", "release_date": "2026-05-30", "release_date_precision": "day"}
            ]})))
            .mount(&api)
            .await;
        let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
        let got = crate::skills::spotify::episodes::resolve_show_episode_pick(
            &client,
            show_pick(),
            Some("about card shuffles"),
            TestDate::from_ymd_opt(2026, 5, 31).unwrap(),
        )
        .await
        .expect("should resolve");
        assert_eq!(got.uri, "spotify:episode:E5");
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
        assert_eq!(
            err,
            crate::skills::spotify::episodes::SelectorMiss::NotFound
        );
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
}
