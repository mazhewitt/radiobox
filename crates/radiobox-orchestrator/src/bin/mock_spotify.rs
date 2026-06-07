//! Dev-only mock of the Spotify Web API.
//!
//! Serves *only* the endpoints the orchestrator's `SpotifyClient` calls, with
//! response bodies whose structure matches what the client parses (see
//! `spotify/{token,http_client,search,playback}.rs`). It exists so the dev VM
//! (UTM) can exercise the full Spotify play path — token refresh, structured
//! search, device-by-name lookup, transfer, play, and now-playing — without
//! ever contacting the real kitchen Spotify account. See
//! `openspec/changes/spotify-dev-web-api-mock/`.
//!
//! It is NOT a Spotify Connect receiver: there is no audio. The orchestrator on
//! UTM points `RADIOBOX_SPOTIFY_ACCOUNTS_BASE` / `RADIOBOX_SPOTIFY_API_BASE` at
//! this server; on the Pi those are unset and the client talks to real Spotify.
//!
//! Listen address: `--listen <host:port>` or `MOCK_SPOTIFY_LISTEN`, default
//! `127.0.0.1:8899`. Pass `:0` to let the OS assign a port — the resolved
//! `host:port` is printed as the first line of stdout for test harnesses.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Form, Json, Router};
use serde_json::{json, Value};

/// The single piece of state: what the mock last "started playing", so a
/// play → currently-playing loop is coherent.
#[derive(Clone, Debug)]
struct NowPlaying {
    uri: String,
    name: String,
}

type AppState = Arc<Mutex<Option<NowPlaying>>>;

#[tokio::main]
async fn main() {
    let listen = listen_addr();
    let addr: SocketAddr = listen
        .parse()
        .unwrap_or_else(|e| panic!("invalid listen addr {listen:?}: {e}"));

    let state: AppState = Arc::new(Mutex::new(None));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| panic!("bind mock-spotify on {addr}: {e}"));
    let bound = listener.local_addr().expect("resolve bound addr");

    // First stdout line is the resolved address (parseable; supports `:0`).
    println!("{bound}");
    eprintln!("mock-spotify listening on {bound} (dev-only, no audio)");

    axum::serve(listener, app(state))
        .await
        .expect("serve mock-spotify");
}

/// Resolve the listen address from `--listen <addr>`, then
/// `MOCK_SPOTIFY_LISTEN`, then the default.
fn listen_addr() -> String {
    let mut args = std::env::args();
    while let Some(a) = args.next() {
        if a == "--listen" {
            if let Some(v) = args.next() {
                return v;
            }
        }
    }
    std::env::var("MOCK_SPOTIFY_LISTEN").unwrap_or_else(|_| "127.0.0.1:8899".to_string())
}

fn app(state: AppState) -> Router {
    Router::new()
        .route("/api/token", post(token))
        .route("/v1/me/player/devices", get(devices))
        .route("/v1/search", get(search))
        .route("/v1/me/player", put(transfer))
        .route("/v1/me/player/play", put(play))
        .route("/v1/me/player/pause", put(no_content))
        .route("/v1/me/player/seek", put(no_content))
        .route("/v1/me/player/next", post(no_content))
        .route("/v1/me/player/previous", post(no_content))
        .route("/v1/me/player/currently-playing", get(currently_playing))
        .with_state(state)
}

/// `POST /api/token` — echo the submitted `refresh_token` back (no rotation),
/// so the dev VM's dummy token keeps working across refreshes.
async fn token(Form(form): Form<HashMap<String, String>>) -> impl IntoResponse {
    let refresh = form
        .get("refresh_token")
        .cloned()
        .unwrap_or_else(|| "mock-refresh-token".to_string());
    Json(json!({
        "access_token": "mock-access-token",
        "refresh_token": refresh,
        "expires_in": 3600,
        "token_type": "Bearer",
    }))
}

/// `GET /v1/me/player/devices` — one device named `Radiobox`, matching the
/// orchestrator's hardcoded `DEVICE_NAME`, so `lookup_device_by_name` resolves.
async fn devices() -> impl IntoResponse {
    Json(json!({
        "devices": [
            {"id": "radiobox-mock", "name": "Radiobox", "is_active": true, "type": "Speaker"}
        ]
    }))
}

/// `GET /v1/search` — every result bucket non-empty so every selection path in
/// `resolve_outcome` resolves to a pick. Item `name` echoes the query `q` so
/// the artist-exact-match fallback path (which compares the top artist's name
/// to the query) succeeds for artist-only queries. One playlist is owned by
/// `spotify` so the playlist + fallback paths resolve.
async fn search(Query(params): Query<HashMap<String, String>>) -> impl IntoResponse {
    let q = params.get("q").cloned().unwrap_or_default();
    Json(json!({
        "tracks": {"items": [
            {"uri": "spotify:track:mocktrack", "name": q, "popularity": 90}
        ]},
        "artists": {"items": [
            {"uri": "spotify:artist:mockartist", "name": q, "popularity": 90}
        ]},
        "albums": {"items": [
            {"uri": "spotify:album:mockalbum", "name": q}
        ]},
        "shows": {"items": [
            {"uri": "spotify:show:mockshow", "name": q}
        ]},
        "playlists": {"items": [
            {"uri": "spotify:playlist:mockplaylist", "name": q, "owner": {"id": "spotify"}}
        ]},
    }))
}

/// `PUT /v1/me/player` — transfer. Always `204`; nothing to record (the
/// follow-up `/play` carries the context).
async fn transfer() -> impl IntoResponse {
    StatusCode::NO_CONTENT
}

/// `PUT /v1/me/player/play` — records the played context/uris as now-playing
/// when a body is present (the play path), or just `204` with no body (the
/// resume path). Always `204`.
async fn play(State(state): State<AppState>, body: Bytes) -> impl IntoResponse {
    if !body.is_empty() {
        if let Ok(v) = serde_json::from_slice::<Value>(&body) {
            if let Some(np) = now_playing_from_body(&v) {
                *state.lock().unwrap_or_else(|p| p.into_inner()) = Some(np);
            }
        }
    }
    StatusCode::NO_CONTENT
}

/// Extract a now-playing item from a play body: `{"uris":[...]}` (track /
/// episode) or `{"context_uri": "..."}` (album / playlist / artist / show).
/// A body-less resume (`None`) leaves the prior now-playing untouched.
fn now_playing_from_body(v: &Value) -> Option<NowPlaying> {
    if let Some(uri) = v
        .get("uris")
        .and_then(|u| u.as_array())
        .and_then(|a| a.first())
        .and_then(|x| x.as_str())
    {
        return Some(NowPlaying {
            uri: uri.to_string(),
            name: "Mock Track".to_string(),
        });
    }
    if let Some(uri) = v.get("context_uri").and_then(|c| c.as_str()) {
        return Some(NowPlaying {
            uri: uri.to_string(),
            name: "Mock Context".to_string(),
        });
    }
    None
}

/// `GET /v1/me/player/currently-playing` — the last recorded play (`200`), or
/// `204` when nothing has played yet.
async fn currently_playing(State(state): State<AppState>) -> Response {
    let np = state.lock().unwrap_or_else(|p| p.into_inner()).clone();
    match np {
        Some(np) => Json(json!({
            "is_playing": true,
            "progress_ms": 1000,
            "item": {
                "name": np.name,
                "uri": np.uri,
                "duration_ms": 200000,
                "artists": [{"name": "Mock Artist"}],
            }
        }))
        .into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

/// Shared `204 No Content` handler for the fire-and-forget player verbs
/// (pause, resume, seek, next, previous).
async fn no_content() -> impl IntoResponse {
    StatusCode::NO_CONTENT
}
