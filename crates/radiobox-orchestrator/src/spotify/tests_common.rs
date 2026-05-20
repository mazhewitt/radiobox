//! Shared `#[cfg(test)]` helpers for the spotify submodule tests.
//!
//! Each verb file (`token`, `http_client`, `search`, `playback`) has its
//! own inline `#[cfg(test)] mod tests` block; they all pull `write_token`,
//! `build_client`, and the wiremock setup helpers from here so the boilerplate
//! is written once.

#![cfg(test)]

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::token::PersistedToken;
use super::SpotifyClient;

pub(super) fn write_token(dir: &TempDir, refresh_token: &str) -> PathBuf {
    let p = dir.path().join("spotify-token.json");
    let tok = PersistedToken {
        refresh_token: refresh_token.to_string(),
        client_id: "test_client_id".to_string(),
        obtained_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs(),
        scopes: "user-read-playback-state user-modify-playback-state user-read-currently-playing"
            .to_string(),
    };
    fs::write(&p, serde_json::to_string_pretty(&tok).unwrap()).unwrap();
    p
}

pub(super) async fn build_client(
    token_path: &std::path::Path,
    accounts: &str,
    api: &str,
) -> SpotifyClient {
    SpotifyClient::from_token_file(token_path.to_path_buf())
        .with_endpoints(accounts.to_string(), api.to_string())
}

pub(super) async fn standard_search_setup() -> (TempDir, std::path::PathBuf, MockServer, MockServer)
{
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "RT");
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer"
        })))
        .mount(&accounts)
        .await;
    (dir, token_path, accounts, api)
}

pub(super) async fn setup_with_device(
    device_id: &str,
    device_name: &str,
) -> (TempDir, std::path::PathBuf, MockServer, MockServer) {
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "RT");
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer"
        })))
        .mount(&accounts)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/me/player/devices"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "devices": [
                {"id": device_id, "name": device_name, "is_active": true, "type": "Speaker"}
            ]
        })))
        .mount(&api)
        .await;
    (dir, token_path, accounts, api)
}
