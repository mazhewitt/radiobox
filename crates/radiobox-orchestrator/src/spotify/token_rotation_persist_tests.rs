//! Refresh-token rotation: the rotated token is written atomically with
//! mode 0600 and the next refresh sends it. Wired in from `token.rs` via
//! `#[path]`.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::super::tests_common::{build_client, write_token};
use super::PersistedToken;

fn token_response(refresh_token: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "access_token": "AT",
        "refresh_token": refresh_token,
        "expires_in": 3600,
        "scope": "user-read-playback-state user-modify-playback-state user-read-currently-playing",
        "token_type": "Bearer",
    }))
}

// spec: spotify-playback/refresh-token-rotation-is-persisted
#[tokio::test]
async fn rotated_refresh_token_is_persisted_0600_and_used_by_next_refresh() {
    let dir = TempDir::new().unwrap();
    let token_path = write_token(&dir, "OLD_RT");
    // Start from a world-readable file so the 0600 assertion means something.
    fs::set_permissions(&token_path, fs::Permissions::from_mode(0o644)).unwrap();
    let inode_before = fs::metadata(&token_path).unwrap().ino();

    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .and(body_string_contains("refresh_token=OLD_RT"))
        .respond_with(token_response("ROTATED_RT"))
        .mount(&accounts)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .and(body_string_contains("refresh_token=ROTATED_RT"))
        .respond_with(token_response("ROTATED_RT"))
        .mount(&accounts)
        .await;

    let client = build_client(&token_path, &accounts.uri(), &api.uri()).await;
    client.refresh().await.expect("first refresh");

    // THEN: the new token is on disk at the token path, mode 0600 ...
    let raw = fs::read_to_string(&token_path).unwrap();
    let persisted: PersistedToken = serde_json::from_str(&raw).unwrap();
    assert_eq!(persisted.refresh_token, "ROTATED_RT");
    let mode = fs::metadata(&token_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "token file mode {:o}", mode);
    // ... written via temp-file + rename: the path now names a new inode
    // (an in-place rewrite would keep the old one) and no temp file is left.
    let inode_after = fs::metadata(&token_path).unwrap().ino();
    assert_ne!(inode_after, inode_before, "token file rewritten in place, not renamed onto");
    let leftovers: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "temp files left: {:?}", leftovers);

    // AND: the next refresh sends the rotated token.
    client.refresh().await.expect("second refresh");
    let bodies: Vec<String> = accounts
        .received_requests()
        .await
        .expect("request recording on")
        .into_iter()
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect();
    assert_eq!(bodies.len(), 2, "token requests: {:?}", bodies);
    assert!(bodies[0].contains("refresh_token=OLD_RT"), "first: {}", bodies[0]);
    assert!(bodies[1].contains("refresh_token=ROTATED_RT"), "second: {}", bodies[1]);
}
