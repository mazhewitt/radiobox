//! Shared test helpers for the playback_control verb submodules.
//!
//! Each verb file (`skip`, `restart`, `volume`, `pause_resume_stop`) has its
//! own inline `#[cfg(test)] mod tests` block; they all pull `test_config`,
//! `bbc_ctx`, `spotify_ctx`, and the resolved-command builders from here so
//! the wiremock setup is written once.

#![cfg(test)]

use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use tokio::sync::RwLock;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::config::{AsrFallback, Config};
use crate::server::ServerState;
use crate::skills::OrchestratorContext;
use crate::spotify::{Provider, SpotifyClient};
use radiobox_voice::{PlaybackAction, ResolvedCommand, ResolvedPlayable};

pub(super) fn test_config() -> Config {
    Config {
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url: "http://127.0.0.1:9".to_string(),
        socks_proxy: None,
        vm_ssh: None,
        dry_run: true,
        tts_url: "http://127.0.0.1:9".to_string(),
        tts_enabled: false,
        tts_timeout_secs: 1,
        whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
        shopping_list_group_jid: String::new(),
        control_group_jid: String::new(),
        whatsapp_inbound_lru_size: 256,
        timer_state_path: std::env::temp_dir().join(format!(
            "radiobox-dispatch-test-{}.json",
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
            "radiobox-dispatch-test-act-{}",
            uuid::Uuid::new_v4()
        )),
        activations_cap: 10,
        activations_max_wav_bytes: 1024,
        wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
        preferences_path: std::env::temp_dir().join(format!(
            "radiobox-dispatch-test-prefs-{}.json",
            uuid::Uuid::new_v4()
        )),
        skill_picker_enabled: false,
        skill_picker_kind: crate::skills::PickerKind::Llm,
        skill_picker_weights_path: std::path::PathBuf::from(
            "/tmp/radiobox-test-picker-weights.json",
        ),
        skill_picker_confidence_threshold: 0.7,
        no_route_wake_confidence: 0.80,
        spotify_token_path: std::path::PathBuf::from("/tmp/radiobox-dispatch-test-no-token.json"),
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

pub(super) fn resolved(action: PlaybackAction) -> ResolvedCommand {
    ResolvedCommand {
        playable: ResolvedPlayable::Playback(action),
        heard_text: action_str(action).to_string(),
    }
}

pub(super) fn action_str(action: PlaybackAction) -> &'static str {
    match action {
        PlaybackAction::Next => "next",
        PlaybackAction::Previous => "previous",
        _ => "other",
    }
}

/// Build an OrchestratorContext with the Bbc provider (default) and no
/// usable Spotify client.
pub(super) fn bbc_ctx() -> OrchestratorContext {
    let state = ServerState::new(test_config()).expect("state");
    // current_provider defaults to Bbc — no mutation needed.
    OrchestratorContext::new(state)
}

/// Build a wiremock-backed Spotify client and an OrchestratorContext
/// pointing at it with current_provider set to Spotify.
pub(super) async fn spotify_ctx(
    dir: &TempDir,
    accounts: &MockServer,
    api: &MockServer,
) -> OrchestratorContext {
    // Write a valid token file so the client isn't degraded.
    let token_path = dir.path().join("spotify-token.json");
    std::fs::write(
        &token_path,
        serde_json::to_string(&serde_json::json!({
            "refresh_token": "RT",
            "client_id": "test_client_id",
            "obtained_at": 0u64,
            "scopes": "user-modify-playback-state",
        }))
        .unwrap(),
    )
    .unwrap();

    // Token refresh mock (accounts server).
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

    // Device lookup mock (api server).
    Mock::given(method("GET"))
        .and(path_regex("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "devices": [{"id": "dev-id", "name": "Radiobox", "is_active": true, "type": "Speaker"}]
        })))
        .mount(api)
        .await;

    let spotify_client = Arc::new(
        SpotifyClient::from_token_file(token_path).with_endpoints(accounts.uri(), api.uri()),
    );

    // Construct base state then swap in our custom spotify_client and
    // set current_provider to Spotify.
    let cfg = Config {
        spotify_token_path: std::path::PathBuf::from("/tmp/radiobox-dispatch-test-no-token.json"),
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
        ..test_config()
    };
    let base = ServerState::new(cfg).expect("state");
    // Unwrap the Arc so we can reconstruct with our custom client.
    let mut inner =
        Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references at this point"));
    inner.spotify_client = spotify_client;
    inner.current_provider = Arc::new(RwLock::new(Provider::Spotify));
    OrchestratorContext::new(Arc::new(inner))
}

/// Build a config pointing the resolver at a wiremock URL (dry_run=false).
pub(super) fn config_with_resolver(resolver_url: String) -> Config {
    Config {
        dry_run: false,
        resolver_url,
        ..test_config()
    }
}

/// BBC ctx with resolver pointed at a wiremock server for /state and /seek.
pub(super) fn bbc_ctx_with_resolver(resolver_url: String) -> OrchestratorContext {
    let state = ServerState::new(config_with_resolver(resolver_url)).expect("state");
    OrchestratorContext::new(state)
}

pub(super) fn restart_resolved() -> ResolvedCommand {
    ResolvedCommand {
        playable: ResolvedPlayable::Playback(PlaybackAction::Restart),
        heard_text: "restart".to_string(),
    }
}

pub(super) fn volume_up_resolved() -> ResolvedCommand {
    ResolvedCommand {
        playable: ResolvedPlayable::Playback(PlaybackAction::VolumeUp),
        heard_text: "louder".to_string(),
    }
}

pub(super) fn volume_set_resolved(level: u8) -> ResolvedCommand {
    ResolvedCommand {
        playable: ResolvedPlayable::Playback(PlaybackAction::VolumeSet(level)),
        heard_text: format!("set volume {level}"),
    }
}
