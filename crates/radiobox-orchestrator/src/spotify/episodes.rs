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
}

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
    /// Fetch the latest episode of a podcast show from Spotify.
    ///
    /// Calls `GET /v1/shows/{id}/episodes?limit=1` and returns the first
    /// item as a `SearchResult` with `kind: ContextKind::Episode`.
    ///
    /// Returns `Ok(None)` when the show has no episodes (empty `items`).
    /// Returns `Err(SpotifyError::Unreachable)` on 5xx or parse failure.
    pub async fn latest_episode(
        &self,
        show_id: &str,
    ) -> Result<Option<SearchResult>, SpotifyError> {
        let path = format!("/v1/shows/{}/episodes?limit=1", show_id);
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
        let parsed: EpisodesPage = serde_json::from_str(&text).map_err(|e| {
            SpotifyError::Unreachable(format!("parse episodes: {}: {}", e, text))
        })?;
        let episode = parsed.items.into_iter().flatten().next();
        Ok(episode.map(|ep| SearchResult {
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
            crate::skills::spotify::expand_show_to_latest_episode(&client, show_pick).await;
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
            crate::skills::spotify::expand_show_to_latest_episode(&client, show_pick).await;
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
            crate::skills::spotify::expand_show_to_latest_episode(&client, show_pick).await;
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
            crate::skills::spotify::expand_show_to_latest_episode(&client, album_pick).await;
        assert_eq!(result.uri, "spotify:album:SOMEALBUM");
        assert_eq!(result.kind, ContextKind::Album);
    }
}
