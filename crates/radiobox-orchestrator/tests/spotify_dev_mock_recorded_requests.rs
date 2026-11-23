//! The dev Spotify mock seen through a recording proxy (`spotify-dev-mock`).
//!
//! Spawns the real `mock-spotify` binary, puts a small recording reverse
//! proxy in front of it, and points the production base-URL seam
//! (`RADIOBOX_SPOTIFY_ACCOUNTS_BASE` / `RADIOBOX_SPOTIFY_API_BASE`, parsed by
//! `SubsystemConfig::from_lookup`) at the proxy. Every request the
//! orchestrator's Spotify client sends is recorded with its method, path,
//! query and body, so the tests can assert both that each verb reached the
//! mock and that the request shape is the real Spotify Web API shape.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

mod http_common;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Router;
use http_common::test_config;
use radiobox_orchestrator::config::SubsystemConfig;
use radiobox_orchestrator::http;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::{NowPlaying, SearchOutcome, StructuredQuery};
use serde_json::{json, Value};
use tempfile::TempDir;

/// Kills the spawned mock when the test ends (incl. on panic).
struct MockProc(Child);
impl Drop for MockProc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_mock() -> (MockProc, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_mock-spotify"))
        .env("MOCK_SPOTIFY_LISTEN", "127.0.0.1:0")
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn mock-spotify");
    let stdout = child.stdout.take().expect("mock stdout");
    let mut line = String::new();
    BufReader::new(stdout)
        .read_line(&mut line)
        .expect("read mock addr line");
    let addr = line.trim().to_string();
    assert!(!addr.is_empty(), "mock did not print a bound address");
    (MockProc(child), format!("http://{addr}"))
}

/// One request as the proxy saw it on its way to the mock.
#[derive(Clone, Debug)]
struct Recorded {
    method: String,
    path: String,
    query: Option<String>,
    body: String,
}

#[derive(Clone)]
struct Proxy {
    upstream: String,
    client: reqwest::Client,
    log: Arc<Mutex<Vec<Recorded>>>,
}

async fn forward(
    State(proxy): State<Proxy>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    proxy.log.lock().unwrap().push(Recorded {
        method: method.to_string(),
        path: uri.path().to_string(),
        query: uri.query().map(str::to_string),
        body: String::from_utf8_lossy(&body).to_string(),
    });
    let path_and_query = uri.path_and_query().map(|p| p.as_str()).unwrap_or("/");
    let mut req = proxy.client.request(
        reqwest::Method::from_bytes(method.as_str().as_bytes()).unwrap(),
        format!("{}{}", proxy.upstream, path_and_query),
    );
    for name in ["content-type", "authorization"] {
        if let Some(v) = headers.get(name) {
            req = req.header(name, v.to_str().unwrap());
        }
    }
    let resp = req.body(body.to_vec()).send().await.expect("proxy to mock");
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap();
    let content_type = resp
        .headers()
        .get("content-type")
        .map(|v| v.to_str().unwrap().to_string());
    let bytes = resp.bytes().await.unwrap();
    let mut out = (status, bytes.to_vec()).into_response();
    if let Some(ct) = content_type {
        out.headers_mut()
            .insert("content-type", ct.parse().unwrap());
    }
    out
}

/// A recording proxy in front of `upstream`; returns its base URL and log.
async fn spawn_recording_proxy(upstream: String) -> (String, Arc<Mutex<Vec<Recorded>>>) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let proxy = Proxy {
        upstream,
        client: reqwest::Client::new(),
        log: log.clone(),
    };
    let app = Router::new().fallback(forward).with_state(proxy);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), log)
}

fn write_dummy_token(dir: &TempDir) -> std::path::PathBuf {
    let p = dir.path().join("spotify-token.json");
    std::fs::write(
        &p,
        json!({
            "refresh_token": "dummy-refresh-token",
            "client_id": "dummy-client-id",
            "obtained_at": 0,
            "scopes": "user-read-playback-state user-modify-playback-state user-read-currently-playing",
        })
        .to_string(),
    )
    .unwrap();
    p
}

/// A `ServerState` whose Spotify bases come from the production env seam,
/// both set to `base`.
fn state_against(base: &str, dir: &TempDir) -> Arc<ServerState> {
    let sub = SubsystemConfig::from_lookup(&|name| match name {
        "RADIOBOX_SPOTIFY_ACCOUNTS_BASE" | "RADIOBOX_SPOTIFY_API_BASE" => Some(base.to_string()),
        _ => None,
    });
    let mut cfg = test_config();
    cfg.spotify_token_path = write_dummy_token(dir);
    cfg.subsystems.spotify_accounts_base = sub.spotify_accounts_base;
    cfg.subsystems.spotify_api_base = sub.spotify_api_base;
    ServerState::new(cfg).expect("server state")
}

async fn spawn_orchestrator(state: Arc<ServerState>) -> String {
    let router = http::router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    format!("http://{addr}")
}

fn find<'a>(log: &'a [Recorded], method: &str, path: &str) -> Vec<&'a Recorded> {
    log.iter()
        .filter(|r| r.method == method && r.path == path)
        .collect()
}

fn form_pairs(body: &str) -> Vec<(String, String)> {
    reqwest::Url::parse(&format!("http://form.invalid/?{body}"))
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

// spec: spotify-dev-mock/configured-bases-redirect-every-spotify-request
#[tokio::test]
async fn configured_bases_send_every_spotify_verb_to_the_mock_in_real_shape() {
    let (_mock, mock_base) = spawn_mock();
    let (proxy_base, log) = spawn_recording_proxy(mock_base).await;
    let dir = TempDir::new().unwrap();
    let state = state_against(&proxy_base, &dir);
    let client = state.spotify_client.clone();

    client.refresh().await.expect("token refresh ok");
    let pick = match client
        .search_structured(&StructuredQuery {
            album: Some("white album".to_string()),
            ..Default::default()
        })
        .await
        .expect("search ok")
    {
        SearchOutcome::Pick(p) => p,
        other => panic!("expected Pick, got {other:?}"),
    };
    let device = client
        .lookup_device_by_name("Radiobox")
        .await
        .expect("device lookup ok")
        .expect("Radiobox device present in mock");
    client
        .play_context(&pick.uri, &pick.kind, &device)
        .await
        .expect("transfer + play ok");
    client.pause().await.expect("pause ok");
    client.resume().await.expect("resume ok");
    client.next().await.expect("skip ok");
    client.seek_to_position_ms(42_000).await.expect("seek ok");
    match client.currently_playing().await.expect("currently-playing ok") {
        NowPlaying::Playing { .. } => {}
        NowPlaying::Idle => panic!("expected Playing after a mocked play"),
    }

    let log = log.lock().unwrap().clone();

    // Token refresh: form-encoded refresh_token grant on /api/token.
    let tokens = find(&log, "POST", "/api/token");
    assert!(!tokens.is_empty(), "no token refresh reached the mock: {log:?}");
    let form = form_pairs(&tokens[0].body);
    for pair in [
        ("grant_type", "refresh_token"),
        ("refresh_token", "dummy-refresh-token"),
        ("client_id", "dummy-client-id"),
    ] {
        assert!(
            form.contains(&(pair.0.to_string(), pair.1.to_string())),
            "token form missing {pair:?}: {form:?}"
        );
    }

    // Search: GET /v1/search with q and type=album.
    let searches = find(&log, "GET", "/v1/search");
    assert!(!searches.is_empty(), "no search reached the mock: {log:?}");
    let q = form_pairs(searches[0].query.as_deref().unwrap_or(""));
    assert!(q.iter().any(|(k, v)| k == "q" && v.contains("white album")), "{q:?}");
    assert!(q.iter().any(|(k, v)| k == "type" && v.contains("album")), "{q:?}");

    // Device lookup.
    assert!(
        !find(&log, "GET", "/v1/me/player/devices").is_empty(),
        "no device lookup reached the mock: {log:?}"
    );

    // Transfer: PUT /v1/me/player {device_ids:[id], play:false}.
    let transfers = find(&log, "PUT", "/v1/me/player");
    assert_eq!(transfers.len(), 1, "{log:?}");
    let transfer: Value = serde_json::from_str(&transfers[0].body).unwrap();
    assert_eq!(transfer, json!({"device_ids": [device.id], "play": false}));

    // Play (with a body + device_id) and resume (no body) both hit /play.
    let plays = find(&log, "PUT", "/v1/me/player/play");
    let play = plays
        .iter()
        .find(|r| !r.body.is_empty())
        .expect("play with a body reached the mock");
    assert_eq!(
        serde_json::from_str::<Value>(&play.body).unwrap(),
        json!({"context_uri": pick.uri})
    );
    assert_eq!(play.query.as_deref(), Some(format!("device_id={}", device.id).as_str()));
    assert!(
        plays.iter().any(|r| r.body.is_empty() && r.query.is_none()),
        "body-less resume did not reach the mock: {log:?}"
    );

    // Pause, skip, seek.
    let pauses = find(&log, "PUT", "/v1/me/player/pause");
    assert_eq!(pauses.len(), 1, "{log:?}");
    assert!(pauses[0].body.is_empty());
    assert!(
        !find(&log, "POST", "/v1/me/player/next").is_empty(),
        "skip did not reach the mock: {log:?}"
    );
    let seeks = find(&log, "PUT", "/v1/me/player/seek");
    assert_eq!(seeks.len(), 1, "{log:?}");
    let seek_q = form_pairs(seeks[0].query.as_deref().unwrap_or(""));
    assert!(seek_q.contains(&("position_ms".to_string(), "42000".to_string())), "{seek_q:?}");
    assert!(seek_q.contains(&("device_id".to_string(), device.id.clone())), "{seek_q:?}");

    // Currently-playing.
    assert!(
        !find(&log, "GET", "/v1/me/player/currently-playing").is_empty(),
        "currently-playing did not reach the mock: {log:?}"
    );
}

// spec: spotify-dev-mock/voice-style-play-succeeds-on-the-dev-vm-with-no-real-spotify
#[tokio::test]
async fn play_spotify_tool_dispatch_plays_against_the_mock_without_real_spotify() {
    let (_mock, mock_base) = spawn_mock();
    let (proxy_base, log) = spawn_recording_proxy(mock_base).await;
    let dir = TempDir::new().unwrap();
    let state = state_against(&proxy_base, &dir);
    // The client's only bases are the mock: real Spotify is never configured.
    assert!(
        state.spotify_client.is_degraded().await.is_none(),
        "dummy token should be non-degraded"
    );
    let base = spawn_orchestrator(state).await;

    let r = reqwest::Client::new()
        .post(format!("{base}/mcp/tools/play_spotify"))
        .json(&json!({ "album": "white album", "heard_text": "play the white album on spotify" }))
        .send()
        .await
        .unwrap();
    let status = r.status();
    let body = r.json::<Value>().await.unwrap();
    assert_eq!(status.as_u16(), 200, "body: {body}");
    assert_eq!(body["ok"], true, "body: {body}");
    assert_eq!(body["tool"], "play_spotify", "body: {body}");
    assert_eq!(body["result"]["state"], "playing", "body: {body}");
    assert_eq!(body["result"]["device_name"], "Radiobox", "body: {body}");

    let log = log.lock().unwrap().clone();
    let order: Vec<(String, String)> = log
        .iter()
        .map(|r| (r.method.clone(), r.path.clone()))
        .collect();
    let pos = |m: &str, p: &str| {
        order
            .iter()
            .position(|(om, op)| om == m && op == p)
            .unwrap_or_else(|| panic!("{m} {p} never reached the mock: {order:?}"))
    };
    let token = pos("POST", "/api/token");
    let search = pos("GET", "/v1/search");
    let devices = pos("GET", "/v1/me/player/devices");
    let transfer = pos("PUT", "/v1/me/player");
    let play = pos("PUT", "/v1/me/player/play");
    assert!(token < search, "token before search: {order:?}");
    assert!(search < devices && devices < transfer && transfer < play, "{order:?}");
    let transfer_body: Value = serde_json::from_str(&log[transfer].body).unwrap();
    assert_eq!(transfer_body["device_ids"][0], "radiobox-mock");
}

/// Dispatch `play_spotify` with `args`, then ask `/mcp/tools/now_playing`.
async fn play_then_ask_now_playing(base: &str, args: Value) -> Value {
    let http = reqwest::Client::new();
    let r = http
        .post(format!("{base}/mcp/tools/play_spotify"))
        .json(&args)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200, "play {args}: {}", r.text().await.unwrap());
    let r = http
        .get(format!("{base}/mcp/tools/now_playing"))
        .send()
        .await
        .unwrap();
    let body = r.json::<Value>().await.unwrap();
    assert_eq!(body["ok"], true, "body: {body}");
    body
}

// spec: spotify-dev-mock/what-s-playing-reflects-the-last-mocked-play
#[tokio::test]
async fn now_playing_reports_the_most_recent_mocked_play() {
    let (_mock, mock_base) = spawn_mock();
    let dir = TempDir::new().unwrap();
    let state = state_against(&mock_base, &dir);
    let base = spawn_orchestrator(state).await;

    // The mock names a track play "Mock Track" and a context play
    // "Mock Context"; alternate them so each answer names the last play.
    let first = play_then_ask_now_playing(&base, json!({ "track": "running up that hill" })).await;
    let second = play_then_ask_now_playing(&base, json!({ "album": "white album" })).await;
    let third = play_then_ask_now_playing(&base, json!({ "track": "running up that hill" })).await;
    for (body, expected) in [
        (&first, "Mock Track"),
        (&second, "Mock Context"),
        (&third, "Mock Track"),
    ] {
        assert_eq!(body["result"]["source"], "spotify", "body: {body}");
        assert_eq!(body["result"]["state"], "playing", "body: {body}");
        assert_eq!(body["result"]["title"], expected, "body: {body}");
    }
}
