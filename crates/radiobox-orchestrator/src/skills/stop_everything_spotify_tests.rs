//! "Stop everything" also pauses Spotify on the Radiobox device when
//! librespot last reported `playing`, whatever the current provider
//! (`.scratch/superseded-turn-resumes-under-newer-turn/02`, unit 1). The
//! two-sources state: Spotify started on `Radiobox` from the phone while a
//! BBC stream plays, so the provider is still BBC.

use std::sync::Arc;

use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::stop_everything::dispatch_stop_everything;
use crate::config::Config;
use crate::server::ServerState;
use crate::skills::OrchestratorContext;
use crate::spotify::Provider;
use radiobox_voice::skill::IntentVia;
use radiobox_voice::{ResolvedCommand, ResolvedPlayable};

/// BBC is the provider; the resolver and the Spotify Web API are wiremocks.
async fn ctx(dir: &TempDir, resolver: &MockServer, spotify: &MockServer) -> OrchestratorContext {
    Mock::given(method("POST"))
        .and(path("/stop"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(crate::resolve::contracts::contract("state/stopped")),
        )
        .mount(resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer",
        })))
        .mount(spotify)
        .await;
    Mock::given(method("PUT"))
        .respond_with(ResponseTemplate::new(204))
        .mount(spotify)
        .await;

    let token_path = dir.path().join("spotify-token.json");
    std::fs::write(
        &token_path,
        json!({
            "refresh_token": "RT",
            "client_id": "test_client_id",
            "obtained_at": 0u64,
            "scopes": "user-modify-playback-state",
        })
        .to_string(),
    )
    .unwrap();
    let config = Config {
        dry_run: false,
        timers_enabled: true,
        resolver_url: resolver.uri(),
        timer_state_path: dir.path().join("timers.json"),
        activations_dir: dir.path().join("activations"),
        preferences_path: dir.path().join("prefs.json"),
        skill_picker_weights_path: dir.path().join("picker-weights.json"),
        spotify_token_path: token_path.clone(),
        lights_config_path: dir.path().join("lights.yaml"),
        hue_app_key_path: dir.path().join("hue-app-key.json"),
        hue_groups_cache_path: dir.path().join("hue-groups.json"),
        shelly_credentials: None,
        ..Config::test_default()
    };
    let base = ServerState::new(config).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    inner.spotify_client = Arc::new(
        crate::spotify::SpotifyClient::from_token_file(token_path)
            .with_endpoints(spotify.uri(), spotify.uri()),
    );
    inner.playback.seed_provider_for_test(Provider::Bbc);
    OrchestratorContext::new(Arc::new(inner))
}

fn stop_everything() -> ResolvedCommand {
    ResolvedCommand {
        playable: ResolvedPlayable::StopEverything,
        heard_text: "stop everything".to_string(),
    }
}

async fn requests(server: &MockServer, m: &str, p: &str) -> Vec<wiremock::Request> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.method.as_str() == m && r.url.path() == p)
        .collect()
}

// spec: voice-timers/panic-verb-pauses-spotify-playing-on-the-radiobox-whatever-the-provider
#[tokio::test]
async fn stop_everything_with_bbc_provider_also_pauses_playing_spotify_on_the_played_device() {
    let dir = TempDir::new().unwrap();
    let resolver = MockServer::start().await;
    let spotify = MockServer::start().await;
    let ctx = ctx(&dir, &resolver, &spotify).await;
    ctx.state
        .spotify_client
        .seed_played_device_for_test("radiobox-id");
    ctx.state
        .spotify_client
        .activity
        .note_event("playing", std::time::Instant::now());

    dispatch_stop_everything(&ctx, &stop_everything(), IntentVia::Regex)
        .await
        .expect("stop everything succeeds");

    assert_eq!(
        requests(&resolver, "POST", "/stop").await.len(),
        1,
        "resolver stop issued"
    );
    let pauses = requests(&spotify, "PUT", "/v1/me/player/pause").await;
    assert_eq!(pauses.len(), 1, "exactly one Spotify pause");
    assert_eq!(
        pauses[0].url.query(),
        Some("device_id=radiobox-id"),
        "the pause is aimed at the device the last play started on"
    );
    assert_eq!(
        ctx.state.conversation.intent().await,
        crate::conversation::PlaybackIntent::UserStopped,
        "no auto-resume of either source on the next listen window"
    );
}

// spec: voice-timers/panic-verb-with-spotify-idle-makes-no-spotify-request
#[tokio::test]
async fn stop_everything_with_librespot_idle_makes_no_spotify_request() {
    let dir = TempDir::new().unwrap();
    let resolver = MockServer::start().await;
    let spotify = MockServer::start().await;
    let ctx = ctx(&dir, &resolver, &spotify).await;
    ctx.state
        .spotify_client
        .seed_played_device_for_test("radiobox-id");
    // Spotify played earlier and was then paused: librespot is not playing.
    let now = std::time::Instant::now();
    ctx.state.spotify_client.activity.note_event("playing", now);
    ctx.state.spotify_client.activity.note_event("paused", now);

    dispatch_stop_everything(&ctx, &stop_everything(), IntentVia::Regex)
        .await
        .expect("stop everything succeeds");

    assert_eq!(
        requests(&resolver, "POST", "/stop").await.len(),
        1,
        "resolver stop issued"
    );
    assert_eq!(
        spotify.received_requests().await.unwrap_or_default().len(),
        0,
        "no Spotify request at all (not even a token refresh)"
    );
}
