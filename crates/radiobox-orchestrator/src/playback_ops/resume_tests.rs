//! Tests for `resume.rs`, split out of the source file so the 800-line
//! tripwire measures production code. Declared from the parent with
//! `#[path]`, so it stays a child module and `use super::*` reaches the
//! private items under test unchanged.

use std::sync::Arc;

use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::config::Config;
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
        dry_run: false,
        spotify_token_path: std::path::PathBuf::from("/tmp/radiobox-resume-test-no-token.json"),
        ..Config::test_default()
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
    inner.playback.seed_provider_for_test(Provider::Bbc);
    Arc::new(inner)
}

// ── BBC ────────────────────────────────────────────────────────────

/// Warm: /state paused → unpause in place, no /play (position preserved).
// spec: provider-named-resume/warm-bbc-on-demand-session-resumes-in-place
// spec: playback/provider-named-resume-switches-the-provider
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
    state.playback.switch_provider(Provider::Spotify).await;
    state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "The Food Programme".to_string(),
            programme_id: Some("b006qnmr".to_string()),
            episode_pid: Some("m0016abc".to_string()),
            programme_title: None,
        })
        .await;

    let outcome = resume_provider(&state, ResumeTarget::Bbc)
        .await
        .expect("ok");
    assert_eq!(
        outcome,
        ResumeProviderOutcome::BbcOnDemand {
            title: "The Food Programme".to_string()
        }
    );
    assert_eq!(state.playback.current_provider().await, Provider::Bbc);
}

fn live_memory() -> LastBbc {
    LastBbc {
        kind: BbcContentKind::Live,
        station_or_title: "bbc_radio_fourfm".to_string(),
        programme_id: None,
        episode_pid: None,
        programme_title: None,
    }
}

fn ok(body: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(body)
}

/// A resolver answering `/state` and `/unpause` with the given responses,
/// whose `/unpause` is expected `unpauses` times and whose `/play` (the
/// live-edge rejoin) `plays` times.
async fn live_resolver(
    state_resp: ResponseTemplate,
    unpause_resp: ResponseTemplate,
    unpauses: u64,
    plays: u64,
) -> MockServer {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(state_resp)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(unpause_resp)
        .expect(unpauses)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ok(contract("play/live-radio")))
        .expect(plays)
        .mount(&resolver)
        .await;
    resolver
}

/// "Resume the BBC" with a live station remembered, while `current` is the
/// current provider. The mock's call counts are verified when it drops.
async fn resume_live(resolver: MockServer, current: Provider) {
    let state = state_with_resolver(resolver.uri());
    state.playback.switch_provider(current).await;
    state.playback.remember_bbc(live_memory()).await;
    let outcome = resume_provider(&state, ResumeTarget::Bbc)
        .await
        .expect("ok");
    assert_eq!(
        outcome,
        ResumeProviderOutcome::BbcLive {
            station_id: "bbc_radio_fourfm".to_string(),
        }
    );
    assert_eq!(state.playback.current_provider().await, Provider::Bbc);
    resolver.verify().await;
}

/// Live, paused, the BBC still the current provider: resume where it was
/// paused. The paused mpv kept buffering the stream, so an unpause continues
/// from the paused position; a fresh /play would jump to the live edge (prod
/// 2026-11-10: "resume" 47 s after "pause" skipped those 47 s).
#[tokio::test]
async fn live_resume_after_pause_unpauses_in_place() {
    let resolver = live_resolver(
        ok(contract("state/paused")),
        ok(contract("unpause/playing")),
        1,
        0,
    )
    .await;
    resume_live(resolver, Provider::Bbc).await;
}

/// The unpause reply can still say `paused` (mpv's own state event trails the
/// reply): that is a resumed stream, not a reason to replay.
#[tokio::test]
async fn live_resume_accepts_an_unpause_still_reporting_paused() {
    let resolver = live_resolver(
        ok(contract("state/paused")),
        ok(contract("unpause/playing").with_field("state", json!("paused"))),
        1,
        0,
    )
    .await;
    resume_live(resolver, Provider::Bbc).await;
}

/// Live, paused, but Spotify has played since: the radio was left paused by
/// the wake that switched provider, not by the user. "Resume the BBC" then
/// rejoins the live edge; an unpause would replay radio from the moment
/// Spotify started.
#[tokio::test]
async fn live_resume_after_spotify_took_over_rejoins_live_edge() {
    let resolver = live_resolver(
        ok(contract("state/paused")),
        ok(contract("unpause/playing")),
        0,
        1,
    )
    .await;
    resume_live(resolver, Provider::Spotify).await;
}

/// Live, stopped (or never started this boot): nothing is paused, so resume
/// rejoins the live edge with a fresh /play. Guard on the unchanged half of
/// the rule (it also passed before live-resume-where-paused): an
/// implementation that unpauses whatever the state would fail here.
#[tokio::test]
async fn live_resume_after_stop_rejoins_live_edge() {
    for state_case in ["state/idle", "state/stopped"] {
        let resolver = live_resolver(
            ok(contract(state_case)),
            ok(contract("unpause/playing")),
            0,
            1,
        )
        .await;
        resume_live(resolver, Provider::Bbc).await;
    }
}

/// Live, paused, but the unpause did not leave a stream that plays: a stall
/// episode's held respawn answers `loading`, a dead mpv `idle`. Resume then
/// rejoins the live edge with a fresh /play (which also resets the stall
/// ledger, as the live-radio spec requires of a voice "resume").
#[tokio::test]
async fn live_resume_falls_back_to_live_edge_when_unpause_does_not_play() {
    for after_unpause in ["loading", "idle", "error"] {
        let resolver = live_resolver(
            ok(contract("state/paused")),
            ok(contract("unpause/playing").with_field("state", json!(after_unpause))),
            1,
            1,
        )
        .await;
        resume_live(resolver, Provider::Bbc).await;
    }
}

/// A resolver that cannot answer `/state`, or whose `/unpause` fails, must not
/// leave the radio silent: resume rejoins the live edge.
#[tokio::test]
async fn live_resume_falls_back_to_live_edge_when_state_or_unpause_fails() {
    let state_fails = live_resolver(
        ResponseTemplate::new(500),
        ok(contract("unpause/playing")),
        0,
        1,
    )
    .await;
    resume_live(state_fails, Provider::Bbc).await;

    let unpause_fails = live_resolver(
        ok(contract("state/paused")),
        ResponseTemplate::new(500),
        1,
        1,
    )
    .await;
    resume_live(unpause_fails, Provider::Bbc).await;
}

/// Cold: /state idle → fetch the episode listing for the stored programme,
/// replay the exact stored episode via /play/chosen, then absolute /seek to
/// the resolver's `resume_from_s` for that episode.
// spec: provider-named-resume/cold-bbc-on-demand-session-replays-from-memory-and-seeks-to-cursor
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
    state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "More or Less".to_string(),
            programme_id: Some("b006qshd".to_string()),
            episode_pid: Some("m0016abc".to_string()),
            programme_title: None,
        })
        .await;

    let outcome = resume_provider(&state, ResumeTarget::Bbc)
        .await
        .expect("ok");
    assert_eq!(
        outcome,
        ResumeProviderOutcome::BbcOnDemand {
            title: "More or Less".to_string()
        }
    );
    assert_eq!(state.playback.current_provider().await, Provider::Bbc);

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
    state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "More or Less".to_string(),
            programme_id: Some("b006qshd".to_string()),
            episode_pid: Some("m0016abc".to_string()),
            programme_title: None,
        })
        .await;

    resume_provider(&state, ResumeTarget::Bbc)
        .await
        .expect("ok");
}

/// Cold, no resume point for the stored episode → replay from the start,
/// no /seek at all.
// spec: provider-named-resume/cold-bbc-on-demand-session-with-no-resume-point-starts-from-the-beginning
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
    state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "More or Less".to_string(),
            programme_id: Some("b006qshd".to_string()),
            episode_pid: Some("m0016abc".to_string()),
            programme_title: None,
        })
        .await;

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
    state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "More or Less".to_string(),
            programme_id: Some("b006qshd".to_string()),
            episode_pid: Some("m0016abc".to_string()),
            programme_title: None,
        })
        .await;

    resume_provider(&state, ResumeTarget::Bbc)
        .await
        .expect("ok");
    assert_eq!(state.playback.current_provider().await, Provider::Bbc);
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
    state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "More or Less".to_string(),
            programme_id: None,
            episode_pid: None,
            programme_title: None,
        })
        .await;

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

/// Cold Tier 3 resume (no episode identity): mounts `/play` matching the
/// expected `name` (`.expect(1)`), returns the outcome. A wrong name means no
/// mock matches and the expectation fails on drop.
async fn cold_tier3_resume_sends(
    station_or_title: &str,
    programme_title: Option<&str>,
    expected_name: &str,
) -> ResumeProviderOutcome {
    use wiremock::matchers::body_partial_json;
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .and(body_partial_json(
            json!({"kind": "audio", "name": expected_name}),
        ))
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
    state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: station_or_title.to_string(),
            programme_id: None,
            episode_pid: None,
            programme_title: programme_title.map(str::to_string),
        })
        .await;
    let outcome = resume_provider(&state, ResumeTarget::Bbc).await;
    resolver.verify().await;
    outcome.expect("ok")
}

/// A composed "<programme> — <episode>" envelope title re-resolves by the
/// programme name, not the full title (which a coverage floor would refuse).
#[tokio::test]
async fn cold_tier3_resume_sends_programme_half_of_composed_title() {
    let outcome = cold_tier3_resume_sends(
        "In Our Time \u{2014} The Battle of Hastings and the Norman Conquest",
        None,
        "In Our Time",
    )
    .await;
    assert_eq!(
        outcome,
        ResumeProviderOutcome::BbcOnDemand {
            title: "In Our Time".to_string()
        }
    );
}

/// A recorded programme title wins over a bare episode envelope title.
#[tokio::test]
async fn cold_tier3_resume_sends_recorded_programme_title() {
    let outcome = cold_tier3_resume_sends(
        "The Battle of Hastings and the Norman Conquest",
        Some("In Our Time"),
        "In Our Time",
    )
    .await;
    assert_eq!(
        outcome,
        ResumeProviderOutcome::BbcOnDemand {
            title: "In Our Time".to_string()
        }
    );
}

/// Known residual: a pre-upgrade memory holding only a bare (possibly
/// episode) title cannot be recovered to the programme name — it is sent
/// unchanged.
#[tokio::test]
async fn cold_tier3_resume_sends_bare_title_unchanged() {
    let outcome = cold_tier3_resume_sends("More or Less", None, "More or Less").await;
    assert_eq!(
        outcome,
        ResumeProviderOutcome::BbcOnDemand {
            title: "More or Less".to_string()
        }
    );
}

/// last_bbc None → NothingPlaying, no resolver playback calls, no switch.
// spec: provider-named-resume/bbc-never-played-this-session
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
    state.playback.switch_provider(Provider::Spotify).await;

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
    assert_eq!(state.playback.current_provider().await, Provider::Spotify);
}

// ── Spotify ────────────────────────────────────────────────────────

/// Warm: resume() 204 → no replay; provider switches to Spotify.
// spec: provider-named-resume/warm-spotify-session-resumes-in-place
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
    state
        .playback
        .remember_spotify(LastSpotify {
            uri: "spotify:playlist:PL1".to_string(),
            kind: ContextKind::Playlist,
            name: "Daily Mix 1".to_string(),
            position_ms: None,
        })
        .await;

    let outcome = resume_provider(&state, ResumeTarget::Spotify)
        .await
        .expect("ok");
    assert_eq!(
        outcome,
        ResumeProviderOutcome::Spotify {
            name: "Daily Mix 1".to_string()
        }
    );
    assert_eq!(state.playback.current_provider().await, Provider::Spotify);
}

/// Cold: bare resume() finds no session → stored context is re-played on the
/// device, then seeks to the stored position; provider switches to Spotify.
// spec: provider-named-resume/cold-spotify-session-replays-context-and-seeks
#[tokio::test]
async fn cold_spotify_session_replays_context_and_seeks() {
    use wiremock::matchers::{body_partial_json, query_param};
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    // Bare resume (no device_id) → 404: the Connect session is gone.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(wiremock::matchers::query_param_is_missing("device_id"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;
    // Replay of the stored context on the device.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/play"))
        .and(query_param("device_id", "dev-id"))
        .and(body_partial_json(json!({"context_uri": "spotify:playlist:PL1"})))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;
    // Seek to the stored position.
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/seek"))
        .and(query_param("position_ms", "45000"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&api)
        .await;

    let state = spotify_state(&accounts, &api, &dir).await;
    state
        .playback
        .remember_spotify(LastSpotify {
            uri: "spotify:playlist:PL1".to_string(),
            kind: ContextKind::Playlist,
            name: "Daily Mix 1".to_string(),
            position_ms: Some(45_000),
        })
        .await;

    let outcome = resume_provider(&state, ResumeTarget::Spotify)
        .await
        .expect("ok");
    assert_eq!(
        outcome,
        ResumeProviderOutcome::Spotify {
            name: "Daily Mix 1".to_string()
        }
    );
    assert_eq!(state.playback.current_provider().await, Provider::Spotify);
    drop(state);
    api.verify().await;
}

/// last_spotify None + no active session → NothingPlaying, no switch.
// spec: provider-named-resume/spotify-never-played-this-session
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
    assert_eq!(state.playback.current_provider().await, Provider::Bbc);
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
    state.playback.remember_bbc(memory).await;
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
