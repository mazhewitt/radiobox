//! The `spotify search shortlist` log line: every candidate a search
//! returned, for replaying real shortlists through a ranker
//! (`.scratch/search-improvements/19-log-the-spotify-shortlist.md`).

use tracing::info;

use super::{
    build_freetext_query, build_search_query, RawArtistRef, SearchOutcome, SearchPage,
    SearchResponse, SpotifyClient, SpotifyError, StructuredQuery,
};

impl SpotifyClient {
    /// `search_structured`'s rungs with nothing played: one entry per rung
    /// (`rung`, `q`, `types`, `shortlist`), each shortlist marked as the log
    /// line marks it. The free-text rung runs whenever its `q` differs from
    /// the structured one, even after a structured hit, so a replay sees both.
    /// Only `GET /v1/search` is called.
    pub async fn search_shortlists(
        &self,
        q: &StructuredQuery,
    ) -> Result<Vec<serde_json::Value>, SpotifyError> {
        let (query_str, types) = build_search_query(q);
        if q.is_empty() || query_str.trim().is_empty() {
            return Err(SpotifyError::Validation("empty query".to_string()));
        }
        let mut rungs = vec![("structured", query_str.clone())];
        let freetext = build_freetext_query(q);
        if !freetext.trim().is_empty() && freetext != query_str {
            rungs.push(("freetext", freetext));
        }
        let mut out = Vec::new();
        for (rung, query) in rungs {
            let (_, shortlist) = self.run_search(q, &query, types, rung).await?;
            out.push(serde_json::json!({
                "rung": rung, "q": query, "types": types, "shortlist": shortlist,
            }));
        }
        Ok(out)
    }
}

/// Every candidate a search returned (at most five per kind, as returned),
/// in kind order, for the `spotify search shortlist` line.
pub(super) fn shortlist(parsed: &SearchResponse) -> Vec<serde_json::Value> {
    fn items<T>(page: &Option<SearchPage<T>>) -> impl Iterator<Item = &T> {
        page.iter().flat_map(|p| p.items.iter().flatten())
    }
    fn names(refs: &[RawArtistRef]) -> Vec<&str> {
        refs.iter().map(|a| a.name.as_str()).collect()
    }
    let entry = |kind: &str, name: &str, uri: &str, artists: Vec<&str>, popularity: Option<u32>| {
        serde_json::json!({
            "kind": kind, "name": name, "artists": artists,
            "popularity": popularity, "uri": uri,
        })
    };
    let mut out = Vec::new();
    out.extend(
        items(&parsed.tracks)
            .map(|t| entry("track", &t.name, &t.uri, names(&t.artists), t.popularity)),
    );
    out.extend(
        items(&parsed.albums)
            .map(|a| entry("album", &a.name, &a.uri, names(&a.artists), a.popularity)),
    );
    out.extend(
        items(&parsed.artists).map(|a| entry("artist", &a.name, &a.uri, vec![], a.popularity)),
    );
    out.extend(items(&parsed.playlists).map(|p| entry("playlist", &p.name, &p.uri, vec![], None)));
    out.extend(items(&parsed.shows).map(|s| entry("show", &s.name, &s.uri, vec![], None)));
    out
}

/// The `spotify search shortlist` line: every returned candidate, with
/// `picked: true` on the one the cascade chose. Nothing when the search
/// returned nothing. Returns the marked shortlist.
pub(super) fn log_shortlist(
    rung: &str,
    query_str: &str,
    mut shortlist: Vec<serde_json::Value>,
    outcome: &SearchOutcome,
) -> Vec<serde_json::Value> {
    if shortlist.is_empty() {
        return shortlist;
    }
    let picked_uri = match outcome {
        SearchOutcome::Pick(r) | SearchOutcome::PhoneticArtist(r) => Some(r.uri.as_str()),
        SearchOutcome::Empty => None,
    };
    if let Some(c) = shortlist
        .iter_mut()
        .find(|c| picked_uri.is_some_and(|u| c["uri"] == u))
    {
        c["picked"] = serde_json::Value::Bool(true);
    }
    info!(
        target: "spotify",
        rung,
        q = query_str,
        shortlist = %serde_json::Value::Array(shortlist.clone()),
        "spotify search shortlist"
    );
    shortlist
}
