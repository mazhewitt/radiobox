//! Sound-alike artist match + the `spotify search attempt` pick fields
//! (`.scratch/search-improvements/16-spotify-soundalike-artist-names.md`).
//! A child of `search` so it can drive the private `resolve_outcome` and
//! `log_search_attempt` directly.

use serde_json::json;

use super::super::{ContextKind, SearchOutcome, SearchResult, StructuredQuery};
use super::{log_search_attempt, resolve_outcome, SearchResponse};

// SYNTHETIC fixtures shaped like `type=artist,album,playlist&limit=5`:
// no safe unattended path to a real Spotify response existed (the dev VM
// runs the spotify-dev-mock, and minting a real token needs an interactive
// `make spotify-auth` login). Real-response check owed via the
// `spotify search attempt` picked_* fields on the Pi.

fn artist_only(artist: &str) -> StructuredQuery {
    StructuredQuery {
        artist: Some(artist.to_string()),
        ..Default::default()
    }
}

/// Artist-path response with a non-Spotify playlist and an album, so a
/// fall-through is observable as an Album pick.
fn artist_path_response(artists: serde_json::Value) -> SearchResponse {
    serde_json::from_value(json!({
        "artists": {"items": artists},
        "albums": {"items": [
            {"uri": "spotify:album:LITERAL", "name": "Love Cat Songs"}
        ]},
        "playlists": {"items": [
            {"uri": "spotify:playlist:ANY", "name": "love cat vibes",
             "owner": {"id": "some_user"}}
        ]}
    }))
    .expect("fixture parses")
}

// spec: spotify-playback/a-sound-alike-artist-plays-and-is-named
#[test]
fn soundalike_artist_is_picked_by_popularity_and_flagged_phonetic() {
    let resp = artist_path_response(json!([
        {"uri": "spotify:artist:LOVECATS", "name": "Lovecats", "popularity": 20},
        {"uri": "spotify:artist:LUVCAT", "name": "Luvcat", "popularity": 60},
        {"uri": "spotify:artist:LOWKEY", "name": "Lo Key", "popularity": 90}
    ]));
    match resolve_outcome(resp, &artist_only("love cat")) {
        SearchOutcome::PhoneticArtist(r) => {
            assert_eq!(r.kind, ContextKind::Artist);
            assert_eq!(r.uri, "spotify:artist:LUVCAT");
            assert_eq!(r.name, "Luvcat");
        }
        other => panic!("expected PhoneticArtist(Luvcat), got {other:?}"),
    }
}

#[test]
fn most_popular_of_several_soundalikes_wins() {
    let resp = artist_path_response(json!([
        {"uri": "spotify:artist:LUVCAT", "name": "Luvcat", "popularity": 60},
        {"uri": "spotify:artist:LUVKAT", "name": "Luv Kat", "popularity": 75}
    ]));
    match resolve_outcome(resp, &artist_only("love cat")) {
        SearchOutcome::PhoneticArtist(r) => assert_eq!(r.uri, "spotify:artist:LUVKAT"),
        other => panic!("expected PhoneticArtist(Luv Kat), got {other:?}"),
    }
}

// spec: spotify-playback/an-exact-artist-match-beats-a-sound-alike
#[test]
fn non_first_exact_artist_match_wins_as_plain_pick() {
    let resp = artist_path_response(json!([
        {"uri": "spotify:artist:TRIBUTE", "name": "Lovecat Tribute", "popularity": 50},
        {"uri": "spotify:artist:LOVECAT", "name": "Love Cat", "popularity": 5}
    ]));
    assert_eq!(
        resolve_outcome(resp, &artist_only("love cat")),
        SearchOutcome::Pick(SearchResult {
            uri: "spotify:artist:LOVECAT".to_string(),
            name: "Love Cat".to_string(),
            kind: ContextKind::Artist,
            fallback_context_uri: None,
        })
    );
}

#[test]
fn exact_artist_match_beats_more_popular_soundalike() {
    let resp = artist_path_response(json!([
        {"uri": "spotify:artist:LUVCAT", "name": "Luvcat", "popularity": 60},
        {"uri": "spotify:artist:LOVECAT", "name": "Lovecat", "popularity": 3}
    ]));
    match resolve_outcome(resp, &artist_only("love cat")) {
        SearchOutcome::Pick(r) => assert_eq!(r.uri, "spotify:artist:LOVECAT"),
        other => panic!("expected exact Pick(Lovecat), got {other:?}"),
    }
}

/// Strict version, pinned: an obscure exact "Wren" beats a popular
/// sound-alike "Ren". A future popularity threshold must change this
/// test visibly.
// spec: spotify-playback/an-exact-artist-match-beats-a-sound-alike
#[test]
fn strict_exact_wren_beats_popular_ren() {
    let resp = artist_path_response(json!([
        {"uri": "spotify:artist:REN", "name": "Ren", "popularity": 70},
        {"uri": "spotify:artist:WREN", "name": "Wren", "popularity": 2}
    ]));
    match resolve_outcome(resp, &artist_only("wren")) {
        SearchOutcome::Pick(r) => assert_eq!(r.uri, "spotify:artist:WREN"),
        other => panic!("expected exact Pick(Wren), got {other:?}"),
    }
}

#[test]
fn no_exact_or_phonetic_artist_keeps_the_fallback() {
    // "Lovecats" (LFKTS) and "Lovecat Tribute" are near, not sound-alike.
    let resp = artist_path_response(json!([
        {"uri": "spotify:artist:LOVECATS", "name": "Lovecats", "popularity": 20},
        {"uri": "spotify:artist:TRIBUTE", "name": "Lovecat Tribute", "popularity": 50}
    ]));
    match resolve_outcome(resp, &artist_only("love cat")) {
        SearchOutcome::Pick(r) => {
            assert_eq!(r.kind, ContextKind::Album);
            assert_eq!(r.uri, "spotify:album:LITERAL");
        }
        other => panic!("expected fallback Pick(Album), got {other:?}"),
    }
}

#[derive(Clone)]
struct Capture(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Serialise the attempt line through a real fmt subscriber.
fn logged_attempt(outcome: &SearchOutcome, top_artist: Option<&str>) -> String {
    let buf = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_writer(Capture(buf.clone()))
        .with_ansi(false)
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        log_search_attempt(
            "structured",
            "love cat",
            "artist,album,playlist",
            outcome,
            top_artist,
        );
    });
    let guard = buf.lock().unwrap_or_else(|e| e.into_inner());
    String::from_utf8_lossy(&guard).into_owned()
}

#[test]
fn search_attempt_log_carries_the_pick_and_top_artist() {
    let line = logged_attempt(
        &SearchOutcome::Pick(SearchResult {
            uri: "spotify:album:LITERAL".to_string(),
            name: "Love Cat Songs".to_string(),
            kind: ContextKind::Album,
            fallback_context_uri: None,
        }),
        Some("Lovecats"),
    );
    assert!(line.contains("spotify search attempt"), "{line}");
    assert!(line.contains("picked_name=\"Love Cat Songs\""), "{line}");
    assert!(line.contains("picked_kind=\"album\""), "{line}");
    assert!(
        line.contains("picked_uri=\"spotify:album:LITERAL\""),
        "{line}"
    );
    assert!(line.contains("top_artist=\"Lovecats\""), "{line}");
    assert!(line.contains("phonetic=false"), "{line}");
}

#[test]
fn search_attempt_log_flags_a_phonetic_artist_pick() {
    let line = logged_attempt(
        &SearchOutcome::PhoneticArtist(SearchResult {
            uri: "spotify:artist:LUVCAT".to_string(),
            name: "Luvcat".to_string(),
            kind: ContextKind::Artist,
            fallback_context_uri: None,
        }),
        Some("Lovecats"),
    );
    assert!(line.contains("picked_name=\"Luvcat\""), "{line}");
    assert!(line.contains("picked_kind=\"artist\""), "{line}");
    assert!(line.contains("phonetic=true"), "{line}");
    // The artist path took the pick: no separate top-artist field.
    assert!(!line.contains("top_artist="), "{line}");
}

#[test]
fn equal_popularity_soundalikes_prefer_the_earlier_spotify_rank() {
    let resp = artist_path_response(json!([
        {"uri": "spotify:artist:LUVCAT", "name": "Luvcat", "popularity": 60},
        {"uri": "spotify:artist:LUVKAT", "name": "Luv Kat", "popularity": 60}
    ]));
    match resolve_outcome(resp, &artist_only("love cat")) {
        SearchOutcome::PhoneticArtist(r) => assert_eq!(r.uri, "spotify:artist:LUVCAT"),
        other => panic!("expected PhoneticArtist(Luvcat), got {other:?}"),
    }
}

#[test]
fn absent_popularity_soundalikes_prefer_the_earlier_spotify_rank() {
    let resp = artist_path_response(json!([
        {"uri": "spotify:artist:LUVCAT", "name": "Luvcat"},
        {"uri": "spotify:artist:LUVKAT", "name": "Luv Kat"}
    ]));
    match resolve_outcome(resp, &artist_only("love cat")) {
        SearchOutcome::PhoneticArtist(r) => assert_eq!(r.uri, "spotify:artist:LUVCAT"),
        other => panic!("expected PhoneticArtist(Luvcat), got {other:?}"),
    }
}

/// "the" encodes to single-letter codes (`0`/`T`); "T" encodes to `T`.
/// Below the minimum code length, so no sound-alike: the fallback plays.
#[test]
fn single_letter_codes_never_make_a_soundalike() {
    let resp = artist_path_response(json!([
        {"uri": "spotify:artist:T", "name": "T", "popularity": 90}
    ]));
    match resolve_outcome(resp, &artist_only("the")) {
        SearchOutcome::Pick(r) => assert_eq!(r.uri, "spotify:album:LITERAL"),
        other => panic!("expected fallback Pick(Album), got {other:?}"),
    }
}

/// A freeform (no-fields) "jazz" must keep the Spotify-owned playlist even
/// though "Yes" shares a Double Metaphone code with it (`AS`): the
/// sound-alike step is for artist requests only.
#[test]
fn freeform_query_never_takes_a_soundalike_artist() {
    let resp: SearchResponse = serde_json::from_value(json!({
        "artists": {"items": [
            {"uri": "spotify:artist:YES", "name": "Yes", "popularity": 80}
        ]},
        "albums": {"items": [
            {"uri": "spotify:album:JAZZALB", "name": "Jazz Classics"}
        ]},
        "playlists": {"items": [
            {"uri": "spotify:playlist:JAZZ", "name": "Jazz Classics",
             "owner": {"id": "spotify"}}
        ]}
    }))
    .expect("fixture parses");
    match resolve_outcome(resp, &StructuredQuery::from_query("jazz")) {
        SearchOutcome::Pick(r) => assert_eq!(r.uri, "spotify:playlist:JAZZ"),
        other => panic!("expected Pick(Spotify jazz playlist), got {other:?}"),
    }
}

/// Precondition for the test above: without the artist-only gate the same
/// "Yes" WOULD be a sound-alike of "jazz" — proves that test can fail.
#[test]
fn yes_is_a_soundalike_of_jazz_as_an_artist_request() {
    let resp = artist_path_response(json!([
        {"uri": "spotify:artist:YES", "name": "Yes", "popularity": 80}
    ]));
    match resolve_outcome(resp, &artist_only("jazz")) {
        SearchOutcome::PhoneticArtist(r) => assert_eq!(r.uri, "spotify:artist:YES"),
        other => panic!("expected PhoneticArtist(Yes), got {other:?}"),
    }
}

/// End-to-end through `search_structured`: the top artist is read from the
/// real response in `run_search` and logged beside the album that played.
#[tokio::test]
async fn search_structured_logs_the_top_artist_beside_the_picked_album() {
    use super::super::tests_common::{build_client, standard_search_setup};
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, ResponseTemplate};

    let (_dir, token_path, accounts, api) = standard_search_setup().await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .and(query_param("q", "love cat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "artists": {"items": [
                {"uri": "spotify:artist:LOVECATS", "name": "Lovecats", "popularity": 20}
            ]},
            "albums": {"items": [
                {"uri": "spotify:album:LITERAL", "name": "Love Cat Songs"}
            ]},
            "playlists": {"items": []}
        })))
        .mount(&api)
        .await;
    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;

    let buf = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_writer(Capture(buf.clone()))
        .with_ansi(false)
        .finish();
    let outcome = {
        // current-thread runtime: the thread-local default covers the awaits.
        let _guard = tracing::subscriber::set_default(subscriber);
        client.search_structured(&artist_only("love cat")).await
    };
    assert!(matches!(outcome, Ok(SearchOutcome::Pick(_))), "{outcome:?}");
    let out = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
    let line = out
        .lines()
        .find(|l| l.contains("spotify search attempt"))
        .unwrap_or_else(|| panic!("no attempt line in {out}"));
    assert!(
        line.contains("picked_uri=\"spotify:album:LITERAL\""),
        "{line}"
    );
    assert!(line.contains("top_artist=\"Lovecats\""), "{line}");
}
