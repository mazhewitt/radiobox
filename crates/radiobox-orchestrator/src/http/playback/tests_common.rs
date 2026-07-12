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

use crate::config::{AsrFallback, Config};
use crate::server::ServerState;
use crate::spotify::{Provider, SpotifyClient};

/// Baseline offline config: every external URL points at a closed port,
/// state paths are uuid-unique temp files, and `dry_run` is false so tests
/// exercise the real HTTP paths against wiremock. Tests that need other
/// values override fields at the call site (`Config { .., ..test_config() }`).
pub(super) fn test_config() -> Config {
    Config {
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url: "http://127.0.0.1:9".to_string(),
        socks_proxy: None,
        vm_ssh: None,
        dry_run: false,
        tts_url: "http://127.0.0.1:9".to_string(),
        tts_enabled: false,
        tts_timeout_secs: 1,
        whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
        shopping_list_group_jid: String::new(),
        control_group_jid: String::new(),
        whatsapp_inbound_lru_size: 256,
        timer_state_path: std::env::temp_dir().join(format!(
            "radiobox-playback-mcp-test-{}.json",
            uuid::Uuid::new_v4()
        )),
        satellite_url: "http://127.0.0.1:9".to_string(),
        chime_file: "timer-fire.wav".to_string(),
        timers_enabled: false,
        asr_url: "http://127.0.0.1:9".to_string(),
        asr_timeout_ms: 100,
        asr_fallback: AsrFallback::GemmaText,
        activations_enabled: false,
        activations_dir: std::env::temp_dir().join(format!(
            "radiobox-playback-mcp-test-act-{}",
            uuid::Uuid::new_v4()
        )),
        activations_cap: 10,
        activations_max_wav_bytes: 1024,
        wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
        preferences_path: std::env::temp_dir().join(format!(
            "radiobox-playback-mcp-test-prefs-{}.json",
            uuid::Uuid::new_v4()
        )),
        skill_picker_enabled: false,
        skill_picker_kind: crate::skills::PickerKind::Llm,
        skill_picker_weights_path: std::path::PathBuf::from(
            "/tmp/radiobox-test-picker-weights.json",
        ),
        skill_picker_confidence_threshold: 0.7,
        no_route_wake_confidence: 0.80,
        spotify_token_path: std::path::PathBuf::from(
            "/tmp/radiobox-playback-mcp-test-no-token.json",
        ),
        lights_config_path: std::path::PathBuf::from("/tmp/test-lights.yaml"),
        hue_app_key_path: std::path::PathBuf::from("/tmp/test-hue-app-key.json"),
        hue_groups_cache_path: std::path::PathBuf::from("/tmp/test-hue-groups.json"),
        listen_watchdog_ms: 20_000,
        reclaim_enabled: false,
        reclaim_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-reclaim.request"),
        reclaim_timeout_ms: 12_000,
        reclaim_poll_interval_ms: 750,
        reclaim_cooldown_ms: 30_000,
        forcestop_enabled: false,
        forcestop_sentinel_path: std::path::PathBuf::from("/tmp/radiobox-test-forcestop.request"),
        forcestop_cooldown_ms: 30_000,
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
