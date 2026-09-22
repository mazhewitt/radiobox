//! Shared scaffolding for the playback MCP-adapter test modules: the
//! baseline test `Config` and the BBC/Spotify `ServerState` builders that
//! every sibling module used to duplicate.
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use tokio::sync::RwLock;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::config::Config;
use crate::server::ServerState;
use crate::spotify::{Provider, SpotifyClient};

/// Baseline offline config: every external URL points at a closed port,
/// state paths are uuid-unique temp files, and `dry_run` is false so tests
/// exercise the real HTTP paths against wiremock. Tests that need other
/// values override fields at the call site (`Config { .., ..test_config() }`).
pub(super) fn test_config() -> Config {
    Config {
        dry_run: false,
        spotify_token_path: std::path::PathBuf::from(
            "/tmp/radiobox-playback-mcp-test-no-token.json",
        ),
        ..Config::test_default()
    }
}

pub(super) fn bbc_state() -> Arc<ServerState> {
    ServerState::new(test_config()).expect("state")
}

pub(super) fn bbc_state_with_resolver(resolver_url: String) -> Arc<ServerState> {
    let cfg = Config {
        resolver_url,
        ..test_config()
    };
    ServerState::new(cfg).expect("state")
}

/// A state on `Provider::Spotify` whose token file does not exist — the
/// degraded-token shape (every Spotify call fails `spotify_unauthorised`).
pub(super) fn degraded_spotify_state() -> Arc<ServerState> {
    let base = ServerState::new(test_config()).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    inner.current_provider = Arc::new(RwLock::new(Provider::Spotify));
    Arc::new(inner)
}

/// Write a valid on-disk refresh token under `dir` and mount the
/// accounts-endpoint token-refresh mock. Returns the token path.
pub(super) async fn spotify_token_file(dir: &TempDir, accounts: &MockServer) -> PathBuf {
    let token_path = dir.path().join("spotify-token.json");
    std::fs::write(
        &token_path,
        serde_json::to_string(&json!({
            "refresh_token": "RT",
            "client_id": "test_client_id",
            "obtained_at": 0u64,
            "scopes": "user-modify-playback-state",
        }))
        .unwrap(),
    )
    .unwrap();

    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT",
            "refresh_token": "RT",
            "expires_in": 3600,
            "token_type": "Bearer",
        })))
        .mount(accounts)
        .await;

    token_path
}

/// Swap a non-degraded Spotify client into `base` and start on
/// `Provider::Spotify`.
pub(super) fn attach_spotify_client(
    base: Arc<ServerState>,
    client: Arc<SpotifyClient>,
) -> Arc<ServerState> {
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    inner.spotify_client = client;
    inner.current_provider = Arc::new(RwLock::new(Provider::Spotify));
    Arc::new(inner)
}

/// Spotify-provider state wired to wiremock `accounts` + Web `api` servers,
/// with the token-refresh and devices mocks mounted.
pub(super) async fn spotify_state_with_config(
    cfg: Config,
    dir: &TempDir,
    accounts: &MockServer,
    api: &MockServer,
) -> Arc<ServerState> {
    let token_path = spotify_token_file(dir, accounts).await;

    Mock::given(method("GET"))
        .and(path_regex("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "devices": [{"id": "dev-id", "name": "Radiobox", "is_active": true, "type": "Speaker"}]
        })))
        .mount(api)
        .await;

    let client = Arc::new(
        SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri()),
    );
    attach_spotify_client(ServerState::new(cfg).expect("state"), client)
}

pub(super) async fn spotify_state(
    dir: &TempDir,
    accounts: &MockServer,
    api: &MockServer,
) -> Arc<ServerState> {
    spotify_state_with_config(test_config(), dir, accounts, api).await
}

/// Spotify-provider state whose Web API endpoint is a closed port — for the
/// §D9 volume tests, which must route via the resolver and never touch the
/// Spotify Web API.
pub(super) async fn spotify_state_with_resolver(
    dir: &TempDir,
    accounts: &MockServer,
    resolver_url: String,
) -> Arc<ServerState> {
    let token_path = spotify_token_file(dir, accounts).await;
    let client = Arc::new(
        SpotifyClient::from_token_file(token_path)
            .with_endpoints(accounts.uri(), "http://127.0.0.1:9".to_string()),
    );
    let cfg = Config {
        resolver_url,
        ..test_config()
    };
    attach_spotify_client(ServerState::new(cfg).expect("state"), client)
}
