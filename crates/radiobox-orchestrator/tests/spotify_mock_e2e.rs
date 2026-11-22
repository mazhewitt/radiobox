//! End-to-end check of the dev Spotify mock (`spotify-dev-web-api-mock`).
//!
//! Spawns the real `mock-spotify` binary on an ephemeral port, points the
//! production env seam (`RADIOBOX_SPOTIFY_ACCOUNTS_BASE` /
//! `RADIOBOX_SPOTIFY_API_BASE`) at it, and drives the `SpotifyClient` that
//! `ServerState::new` builds through search → device lookup → play →
//! currently-playing for each selection path. This exercises the actual
//! HTTP/refresh code against the actual mock — no `#[cfg(test)]` hooks — so
//! it doubles as a check that the env-configurable bases reach the live
//! client end to end.
//!
//! The env values are parsed by `SubsystemConfig::from_lookup` (the parser
//! `Config::from_env` uses) rather than set on the process, copied into a
//! `Config`, and handed to `ServerState::new` — so dropping or swapping the
//! production `.with_endpoints(...)` wiring sends this test to real Spotify
//! and fails it.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

mod http_common;

use http_common::test_config;
use radiobox_orchestrator::config::SubsystemConfig;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::spotify::{ContextKind, NowPlaying, SearchOutcome, StructuredQuery};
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
    (MockProc(child), addr)
}

fn write_dummy_token(dir: &TempDir) -> std::path::PathBuf {
    let p = dir.path().join("spotify-token.json");
    std::fs::write(
        &p,
        serde_json::json!({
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

// spec: spotify-dev-mock/device-lookup-resolves-against-the-mock
// spec: spotify-dev-mock/each-search-selection-path-resolves-to-a-pick
#[tokio::test]
async fn dev_mock_serves_full_play_path_for_every_selection_kind() {
    let (_mock, addr) = spawn_mock();
    let base = format!("http://{addr}");
    // The production seam — exactly what the dev VM's orchestrator.env sets,
    // parsed by the same `Config` reader and wired by `ServerState::new`.
    let sub = SubsystemConfig::from_lookup(&|name| match name {
        "RADIOBOX_SPOTIFY_ACCOUNTS_BASE" | "RADIOBOX_SPOTIFY_API_BASE" => Some(base.clone()),
        _ => None,
    });

    let dir = TempDir::new().unwrap();
    let mut cfg = test_config();
    cfg.spotify_token_path = write_dummy_token(&dir);
    cfg.subsystems.spotify_accounts_base = sub.spotify_accounts_base;
    cfg.subsystems.spotify_api_base = sub.spotify_api_base;
    let state = ServerState::new(cfg).expect("server state");
    let client = state.spotify_client.clone();
    assert!(
        client.is_degraded().await.is_none(),
        "dummy token should be non-degraded"
    );

    // (query, expected kind) for each resolve_outcome selection path.
    let cases = [
        (
            StructuredQuery {
                track: Some("running up that hill".to_string()),
                ..Default::default()
            },
            ContextKind::Track,
        ),
        (
            StructuredQuery {
                album: Some("white album".to_string()),
                ..Default::default()
            },
            ContextKind::Album,
        ),
        (
            StructuredQuery {
                playlist: Some("release radar".to_string()),
                ..Default::default()
            },
            ContextKind::Playlist,
        ),
        (
            // artist-only → bare query → fallback artist-exact-match path,
            // which only fires because the mock echoes `q` into the artist name.
            StructuredQuery {
                artist: Some("the beatles".to_string()),
                ..Default::default()
            },
            ContextKind::Artist,
        ),
        (
            StructuredQuery {
                show: Some("hard fork".to_string()),
                ..Default::default()
            },
            ContextKind::Show,
        ),
    ];

    for (query, expected_kind) in cases {
        let pick = match client.search_structured(&query).await.expect("search ok") {
            SearchOutcome::Pick(p) => p,
            other => panic!("expected Pick for {query:?}, got {other:?}"),
        };
        assert_eq!(pick.kind, expected_kind, "kind mismatch for {query:?}");

        let device = client
            .lookup_device_by_name("Radiobox")
            .await
            .expect("device lookup ok")
            .expect("Radiobox device present in mock");

        client
            .play_context(&pick.uri, &pick.kind, &device)
            .await
            .expect("play_context ok");

        match client
            .currently_playing()
            .await
            .expect("currently-playing ok")
        {
            NowPlaying::Playing { title, .. } => {
                assert!(!title.is_empty(), "now-playing title should be populated");
            }
            NowPlaying::Idle => panic!("expected Playing after play_context for {query:?}"),
        }

        // The skip path is spec-required ("every … skip … request is sent to
        // the mock"); exercise it through the real device-lookup + POST flow.
        client.next().await.expect("next ok");
    }
}
