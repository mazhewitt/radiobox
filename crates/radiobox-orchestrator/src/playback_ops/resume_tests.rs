//! Tests for `resume.rs`, split out of the source file so the 800-line
//! tripwire measures production code. Declared from the parent with
//! `#[path]`, so it stays a child module and `use super::*` reaches the
//! private items under test unchanged.

use std::sync::Arc;

use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::sync::RwLock;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::config::{AsrFallback, Config};
use crate::resolve::contracts::{contract, ContractExt};
use crate::server::{BbcContentKind, LastBbc, LastSpotify, ServerState};
use crate::spotify::{ContextKind, Provider, SpotifyClient};

use super::{resume_provider, ResumeProviderOutcome, ResumeTarget};

/// One `GET /programmes/:pid/episodes` entry with the resolver's exact field
/// set (`subtitle`, `published_at`, `last_played_at` included), taken from the
/// generated contract fixture (`contracts/resolver/**`) so a wire change is a
/// red test here rather than a stale hand-typed subset. The test says only
/// what its case varies.
fn episode_entry(pid: &str, title: &str, heard: bool, resume_from_s: Option<f64>) -> Value {
    let mut entry = contract("programmes-episodes/plain")["episodes"][0].clone();
    entry = entry
        .with_field("episode_pid", json!(pid))
        .with_field("title", json!(title))
        .with_field("heard", json!(heard))
        .with_field("resume_from_s", json!(resume_from_s))
        .with_field("last_played_at", Value::Null);
    entry
}

/// The listing body over those entries.
fn listing(episodes: Vec<Value>) -> Value {
    contract("programmes-episodes/plain").with_field("episodes", Value::Array(episodes))
}

/// The `POST /play/chosen` reply for the stored episode.
fn play_chosen(title: &str, episode_pid: &str) -> Value {
    contract("play-chosen/tier1-by-pid")
        .with_field("title", json!(title))
        .with_field("episode_pid", json!(episode_pid))
}

fn test_config() -> Config {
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
            "radiobox-resume-test-{}.json",
            uuid::Uuid::new_v4()
        )),
        satellite_url: "http://127.0.0.1:9".to_string(),
        chime_file: "timer-fire.wav".to_string(),
        timers_enabled: false,
        asr_url: "http://127.0.0.1:9".to_string(),
        asr_timeout_ms: 100,
        asr_fallback: AsrFallback::GemmaText,
        activations_enabled: false,
        activations_dir: std::env::temp_dir()
            .join(format!("radiobox-resume-test-act-{}", uuid::Uuid::new_v4())),
        activations_cap: 10,
        activations_max_wav_bytes: 1024,
        wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
        preferences_path: std::env::temp_dir().join(format!(
            "radiobox-resume-test-prefs-{}.json",
            uuid::Uuid::new_v4()
        )),
        skill_picker_enabled: false,
        skill_picker_kind: crate::skills::PickerKind::Llm,
        skill_picker_weights_path: std::path::PathBuf::from(
            "/tmp/radiobox-test-picker-weights.json",
        ),
        skill_picker_confidence_threshold: 0.7,
        no_route_wake_confidence: 0.80,
        spotify_token_path: std::path::PathBuf::from("/tmp/radiobox-resume-test-no-token.json"),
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

fn state_with_resolver(resolver_url: String) -> Arc<ServerState> {
    ServerState::new(Config {
        resolver_url,
        ..test_config()
    })
    .expect("state")
}

async fn spotify_state(accounts: &MockServer, api: &MockServer, dir: &TempDir) -> Arc<ServerState> {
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
            "access_token": "AT", "refresh_token": "RT", "expires_in": 3600, "token_type": "Bearer"
        })))
        .mount(accounts)
        .await;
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
    let base = ServerState::new(test_config()).expect("state");
    let mut inner = Arc::try_unwrap(base).unwrap_or_else(|_| panic!("no other Arc references"));
    inner.spotify_client = spotify_client;
    // Start on BBC so we can assert the switch to Spotify on success.
    inner.current_provider = Arc::new(RwLock::new(Provider::Bbc));
    Arc::new(inner)
}

// ── BBC ────────────────────────────────────────────────────────────

/// Warm: /state paused → unpause in place, no /play (position preserved).
#[tokio::test]
async fn warm_bbc_unpause_keeps_position_and_switches() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/paused")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"state": "playing"})))
        .expect(1)
        .mount(&resolver)
        .await;
    // A /play call here would be a bug (warm path must not re-resolve).
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&resolver)
        .await;

    let state = state_with_resolver(resolver.uri());
    *state.current_provider.write().await = Provider::Spotify;
    *state.last_bbc.write().await = Some(LastBbc {
        kind: BbcContentKind::OnDemand,
        station_or_title: "The Food Programme".to_string(),
        programme_id: Some("b006qnmr".to_string()),
        episode_pid: Some("m0016abc".to_string()),
        programme_title: None,
    });

    let outcome = resume_provider(&state, ResumeTarget::Bbc)
        .await
        .expect("ok");
    assert_eq!(
        outcome,
        ResumeProviderOutcome::BbcOnDemand {
            title: "The Food Programme".to_string()
        }
    );
    assert_eq!(*state.current_provider.read().await, Provider::Bbc);
}

/// Live: ALWAYS rejoin the live edge via a fresh /play — never warm-unpause
/// (a paused live HLS stream can't be unpaused → silence). No /unpause.
#[tokio::test]
async fn live_resume_rejoins_live_edge_never_unpauses() {
    let resolver = MockServer::start().await;
    // A warm probe / unpause here would be the old buggy behaviour.
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/live-radio")))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = state_with_resolver(resolver.uri());
    *state.current_provider.write().await = Provider::Spotify;
    *state.last_bbc.write().await = Some(LastBbc {
        kind: BbcContentKind::Live,
        station_or_title: "bbc_radio_fourfm".to_string(),
        programme_id: None,
        episode_pid: None,
        programme_title: None,
    });

    let outcome = resume_provider(&state, ResumeTarget::Bbc)
        .await
        .expect("ok");
    assert_eq!(
        outcome,
        ResumeProviderOutcome::BbcLive {
            station_id: "bbc_radio_fourfm".to_string()
        }
    );
    assert_eq!(*state.current_provider.read().await, Provider::Bbc);
}

/// Cold: /state idle → fetch the episode listing for the stored programme,
/// replay the exact stored episode via /play/chosen, then absolute /seek to
/// the resolver's `resume_from_s` for that episode.
#[tokio::test]
async fn cold_bbc_on_demand_replays_episode_and_seeks_to_resolver_resume_point() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/programmes/b006qshd/episodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(listing(vec![
            episode_entry("m0099999", "A newer one", false, Some(12.0)),
            episode_entry("m0016abc", "Ours", true, Some(300.0)),
        ])))
        .expect(1)
        .mount(&resolver)
        .await;
    // A title re-resolve here would be a bug — the episode is replayed by pid.
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .and(wiremock::matchers::body_partial_json(json!({
            "programme_id": "b006qshd",
            "episode_pid": "m0016abc"
        })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(play_chosen("More or Less", "m0016abc")),
        )
        .expect(1)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .and(wiremock::matchers::body_json(json!({"position_s": 300})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = state_with_resolver(resolver.uri());
    *state.last_bbc.write().await = Some(LastBbc {
        kind: BbcContentKind::OnDemand,
        station_or_title: "More or Less".to_string(),
        programme_id: Some("b006qshd".to_string()),
        episode_pid: Some("m0016abc".to_string()),
        programme_title: None,
    });

    let outcome = resume_provider(&state, ResumeTarget::Bbc)
        .await
        .expect("ok");
    assert_eq!(
        outcome,
        ResumeProviderOutcome::BbcOnDemand {
            title: "More or Less".to_string()
        }
    );
    assert_eq!(*state.current_provider.read().await, Provider::Bbc);

    // Ordering is load-bearing: starting playback resets the resolver's
    // stored position for the episode to 0, so the listing MUST be read
    // before /play/chosen or the resume point is always lost.
    let requests = resolver
        .received_requests()
        .await
        .expect("recorded requests");
    let position = |p: &str| {
        requests
            .iter()
            .position(|r| r.url.path() == p)
            .unwrap_or_else(|| panic!("no request to {p}"))
    };
    assert!(
        position("/programmes/b006qshd/episodes") < position("/play/chosen"),
        "the listing GET must precede /play/chosen: {:?}",
        requests
            .iter()
            .map(|r| r.url.path().to_string())
            .collect::<Vec<_>>()
    );
}

/// A sub-floor resume point is ignored: the same defensive floor the other
/// two call sites apply, in case a stale resolver sends one.
#[tokio::test]
async fn cold_bbc_on_demand_ignores_a_sub_floor_resume_point() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/programmes/b006qshd/episodes"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(listing(vec![episode_entry(
                "m0016abc",
                "Ours",
                true,
                Some(30.0),
            )])),
        )
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(play_chosen("More or Less", "m0016abc")),
        )
        .expect(1)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .expect(0)
        .mount(&resolver)
        .await;

    let state = state_with_resolver(resolver.uri());
    *state.last_bbc.write().await = Some(LastBbc {
        kind: BbcContentKind::OnDemand,
        station_or_title: "More or Less".to_string(),
        programme_id: Some("b006qshd".to_string()),
        episode_pid: Some("m0016abc".to_string()),
        programme_title: None,
    });

    resume_provider(&state, ResumeTarget::Bbc)
        .await
        .expect("ok");
}

/// Cold, no resume point for the stored episode → replay from the start,
/// no /seek at all.
#[tokio::test]
async fn cold_bbc_on_demand_without_resume_point_does_not_seek() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/programmes/b006qshd/episodes"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(listing(vec![episode_entry(
                "m0016abc", "Ours", false, None,
            )])),
        )
        .expect(1)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(play_chosen("More or Less", "m0016abc")),
        )
        .expect(1)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&resolver)
        .await;

    let state = state_with_resolver(resolver.uri());
    *state.last_bbc.write().await = Some(LastBbc {
        kind: BbcContentKind::OnDemand,
        station_or_title: "More or Less".to_string(),
        programme_id: Some("b006qshd".to_string()),
        episode_pid: Some("m0016abc".to_string()),
        programme_title: None,
    });

    let outcome = resume_provider(&state, ResumeTarget::Bbc)
        .await
        .expect("ok");
    assert_eq!(
        outcome,
        ResumeProviderOutcome::BbcOnDemand {
            title: "More or Less".to_string()
        }
    );
}

/// Cold, the listing call fails → fail open: still replay the stored
/// episode, from the start, rather than refusing the resume.
#[tokio::test]
async fn cold_bbc_on_demand_listing_failure_replays_from_start() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/programmes/b006qshd/episodes"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .and(wiremock::matchers::body_partial_json(
            json!({"episode_pid": "m0016abc"}),
        ))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(play_chosen("More or Less", "m0016abc")),
        )
        .expect(1)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&resolver)
        .await;

    let state = state_with_resolver(resolver.uri());
    *state.last_bbc.write().await = Some(LastBbc {
        kind: BbcContentKind::OnDemand,
        station_or_title: "More or Less".to_string(),
        programme_id: Some("b006qshd".to_string()),
        episode_pid: Some("m0016abc".to_string()),
        programme_title: None,
    });

    resume_provider(&state, ResumeTarget::Bbc)
        .await
        .expect("ok");
    assert_eq!(*state.current_provider.read().await, Provider::Bbc);
}

/// Legacy / Tier 3: no stored episode pid → today's title re-resolve via
/// /play, no listing, no seek.
#[tokio::test]
async fn cold_bbc_on_demand_without_episode_pid_re_resolves_by_title() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/tier1")))
        .expect(1)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&resolver)
        .await;

    let state = state_with_resolver(resolver.uri());
    *state.last_bbc.write().await = Some(LastBbc {
        kind: BbcContentKind::OnDemand,
        station_or_title: "More or Less".to_string(),
        programme_id: None,
        episode_pid: None,
        programme_title: None,
    });

    let outcome = resume_provider(&state, ResumeTarget::Bbc)
        .await
        .expect("ok");
    assert_eq!(
        outcome,
        ResumeProviderOutcome::BbcOnDemand {
            title: "More or Less".to_string()
        }
    );
}

/// last_bbc None → NothingPlaying, no resolver playback calls, no switch.
#[tokio::test]
async fn bbc_never_played_is_nothing_playing() {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&resolver)
        .await;

    let state = state_with_resolver(resolver.uri());
    *state.current_provider.write().await = Provider::Spotify;

    let outcome = resume_provider(&state, ResumeTarget::Bbc)
        .await
        .expect("ok");
    assert_eq!(
        outcome,
        ResumeProviderOutcome::NothingPlaying {
            target: ResumeTarget::Bbc
        }
    );
    // No switch on the nothing-playing branch.
    assert_eq!(*state.current_provider.read().await, Provider::Spotify);
}

// ── Spotify ────────────────────────────────────────────────────────

/// Warm: resume() 204 → no replay; provider switches to Spotify.
#[tokio::test]
async fn warm_spotify_resume_switches_provider() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;
    // A transfer call would indicate a cold replay — must not happen.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&api)
        .await;

    let state = spotify_state(&accounts, &api, &dir).await;
    *state.last_spotify.write().await = Some(LastSpotify {
        uri: "spotify:playlist:PL1".to_string(),
        kind: ContextKind::Playlist,
        name: "Daily Mix 1".to_string(),
        position_ms: None,
    });

    let outcome = resume_provider(&state, ResumeTarget::Spotify)
        .await
        .expect("ok");
    assert_eq!(
        outcome,
        ResumeProviderOutcome::Spotify {
            name: "Daily Mix 1".to_string()
        }
    );
    assert_eq!(*state.current_provider.read().await, Provider::Spotify);
}

/// last_spotify None + no active session → NothingPlaying, no switch.
#[tokio::test]
async fn spotify_never_played_is_nothing_playing() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    // resume() → 404 → DeviceNotFound → cold path, but last_spotify is None.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&api)
        .await;

    let state = spotify_state(&accounts, &api, &dir).await;
    // last_spotify stays None.

    let outcome = resume_provider(&state, ResumeTarget::Spotify)
        .await
        .expect("ok");
    assert_eq!(
        outcome,
        ResumeProviderOutcome::NothingPlaying {
            target: ResumeTarget::Spotify
        }
    );
    assert_eq!(*state.current_provider.read().await, Provider::Bbc);
}

/// The remembered `station_or_title` is the resolver's play envelope title,
/// which on Tier 1 may arrive as the composed `"<programme> — <episode>"`
/// string (the reply beat mpv's `media-title` event). Replaying it as the
/// candidate title would make the resolver compose a doubled
/// `"More or Less — Bare minimum — <episode>"` label and speak it; the
/// PROGRAMME is what both the candidate and the confirmation carry.
#[tokio::test]
async fn cold_bbc_on_demand_replays_a_compound_title_under_the_programme() {
    let outcome = cold_resume_with_memory(LastBbc {
        kind: BbcContentKind::OnDemand,
        station_or_title: "More or Less \u{2014} Bare minimum".to_string(),
        programme_id: Some("b006qshd".to_string()),
        episode_pid: Some("m0016abc".to_string()),
        programme_title: Some("More or Less".to_string()),
    })
    .await;
    assert_eq!(
        outcome,
        ResumeProviderOutcome::BbcOnDemand {
            title: "More or Less".to_string()
        }
    );
}

/// The same memory recorded after the `media-title` event landed: the bare
/// EPISODE title. Replaying that as the candidate title composes
/// `"<episode> — <episode>"`; the recorded `programme_title` is authoritative.
#[tokio::test]
async fn cold_bbc_on_demand_replays_a_bare_episode_title_under_the_programme() {
    let outcome = cold_resume_with_memory(LastBbc {
        kind: BbcContentKind::OnDemand,
        station_or_title: "Bare minimum".to_string(),
        programme_id: Some("b006qshd".to_string()),
        episode_pid: Some("m0016abc".to_string()),
        programme_title: Some("More or Less".to_string()),
    })
    .await;
    assert_eq!(
        outcome,
        ResumeProviderOutcome::BbcOnDemand {
            title: "More or Less".to_string()
        }
    );
}

/// Drive a cold on-demand resume against a resolver that accepts
/// `/play/chosen` ONLY when the candidate title is the programme.
async fn cold_resume_with_memory(memory: LastBbc) -> ResumeProviderOutcome {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/programmes/b006qshd/episodes"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(listing(vec![episode_entry(
                "m0016abc",
                "Bare minimum",
                false,
                None,
            )])),
        )
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .and(wiremock::matchers::body_partial_json(json!({
            "title": "More or Less",
            "episode_pid": "m0016abc"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(play_chosen(
            "More or Less \u{2014} Bare minimum",
            "m0016abc",
        )))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = state_with_resolver(resolver.uri());
    *state.last_bbc.write().await = Some(memory);
    resume_provider(&state, ResumeTarget::Bbc)
        .await
        .expect("ok")
}

/// A pre-upgrade memory has no `programme_title`, so the label falls back to
/// the envelope title — splitting off the episode when the recorded title is
/// the composed shape, and passing a bare title through untouched.
#[test]
fn programme_label_falls_back_to_the_left_half_of_a_compound_title() {
    let memory = |station_or_title: &str, programme_title: Option<&str>| LastBbc {
        kind: BbcContentKind::OnDemand,
        station_or_title: station_or_title.to_string(),
        programme_id: None,
        episode_pid: None,
        programme_title: programme_title.map(str::to_string),
    };
    assert_eq!(
        memory("More or Less \u{2014} Bare minimum", None).programme_label(),
        "More or Less"
    );
    assert_eq!(
        memory("Bare minimum", None).programme_label(),
        "Bare minimum"
    );
    assert_eq!(
        memory("More or Less \u{2014} Bare minimum", Some("More or Less")).programme_label(),
        "More or Less",
        "a recorded programme title always wins over the split"
    );
}
