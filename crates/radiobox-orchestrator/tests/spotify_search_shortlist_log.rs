//! Every Spotify search attempt that returns anything logs its whole
//! shortlist (`target: "spotify"`, message `spotify search shortlist`), so
//! real shortlists can be replayed through a ranker later
//! (`.scratch/search-improvements/19-log-the-spotify-shortlist.md`).
//!
//! Own test binary because the tests install a log-capturing subscriber.

use std::io::Write;
use std::sync::{Arc, Mutex};

use radiobox_orchestrator::spotify::SpotifyClient;
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Captured;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// A client whose `/v1/search` answers `body`.
async fn client_answering(body: Value) -> (TempDir, MockServer, MockServer, SpotifyClient) {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT",
            "expires_in": 3600, "token_type": "Bearer",
        })))
        .mount(&accounts)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&api)
        .await;
    let token_path = dir.path().join("spotify-token.json");
    std::fs::write(
        &token_path,
        json!({"refresh_token": "RT", "client_id": "cid", "obtained_at": 0u64, "scopes": ""})
            .to_string(),
    )
    .unwrap();
    let client =
        SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri());
    (dir, accounts, api, client)
}

fn capture() -> (Captured, tracing::subscriber::DefaultGuard) {
    let buf = Captured::default();
    let sub = tracing_subscriber::fmt()
        .with_writer(buf.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    (buf.clone(), tracing::subscriber::set_default(sub))
}

fn shortlist_lines(buf: &Captured) -> Vec<String> {
    String::from_utf8(buf.0.lock().unwrap().clone())
        .unwrap()
        .lines()
        .filter(|l| l.contains("spotify search shortlist"))
        .map(str::to_string)
        .collect()
}

/// Pull the `shortlist=<json>` field out of a formatted line.
fn shortlist_of(line: &str) -> Vec<Value> {
    let start = line.find("shortlist=").expect("shortlist field") + "shortlist=".len();
    let mut de = serde_json::Deserializer::from_str(&line[start..]).into_iter::<Value>();
    de.next().unwrap().unwrap().as_array().unwrap().clone()
}

#[tokio::test]
async fn shortlist_logs_every_candidate_with_artists_and_one_pick() {
    let (_d, _a, _api, client) = client_answering(json!({
        "artists": {"items": [
            {"uri": "spotify:artist:beatles", "name": "The Beatles", "popularity": 90},
            {"uri": "spotify:artist:tribute", "name": "Beatles Tribute", "popularity": 20}
        ]},
        "albums": {"items": [
            {"uri": "spotify:album:abbey", "name": "Abbey Road", "popularity": 80,
             "artists": [{"name": "The Beatles", "uri": "spotify:artist:beatles"}]}
        ]},
        "playlists": {"items": [
            {"uri": "spotify:playlist:best", "name": "This Is The Beatles",
             "owner": {"id": "spotify"}},
            null
        ]},
        "tracks": {"items": [
            {"uri": "spotify:track:ct", "name": "Come Together", "popularity": 85,
             "artists": [{"name": "The Beatles", "uri": "spotify:artist:beatles"},
                         {"name": "Guest", "uri": "spotify:artist:guest"}]}
        ]}
    }))
    .await;
    let (buf, _g) = capture();

    client.search("the beatles").await.expect("search");

    let lines = shortlist_lines(&buf);
    assert_eq!(lines.len(), 1, "one shortlist line: {lines:?}");
    let line = &lines[0];
    assert!(
        line.contains("rung=\"structured\"") || line.contains("rung=structured"),
        "{line}"
    );
    assert!(line.contains("the beatles"), "query on the line: {line}");
    let list = shortlist_of(line);
    assert_eq!(list.len(), 5, "every non-null candidate: {list:?}");
    let by_uri = |u: &str| list.iter().find(|c| c["uri"] == u).cloned().unwrap();
    let track = by_uri("spotify:track:ct");
    assert_eq!(track["kind"], "track");
    assert_eq!(track["name"], "Come Together");
    assert_eq!(track["popularity"], 85);
    assert_eq!(track["artists"], json!(["The Beatles", "Guest"]));
    let album = by_uri("spotify:album:abbey");
    assert_eq!(album["kind"], "album");
    assert_eq!(album["artists"], json!(["The Beatles"]));
    assert_eq!(album["popularity"], 80);
    assert_eq!(by_uri("spotify:artist:tribute")["popularity"], 20);
    assert_eq!(by_uri("spotify:playlist:best")["kind"], "playlist");
    let picked: Vec<&Value> = list.iter().filter(|c| c["picked"] == true).collect();
    assert_eq!(picked.len(), 1, "exactly one pick: {list:?}");
    assert_eq!(picked[0]["uri"], "spotify:artist:beatles");
}

#[tokio::test]
async fn empty_search_logs_no_shortlist() {
    let (_d, _a, _api, client) = client_answering(json!({
        "artists": {"items": []}, "albums": {"items": []}, "playlists": {"items": []}
    }))
    .await;
    let (buf, _g) = capture();

    client.search("nothing at all").await.expect("search");

    assert!(shortlist_lines(&buf).is_empty());
}
