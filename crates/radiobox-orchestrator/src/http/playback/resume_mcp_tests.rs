//! Bare `playback_control(resume)` while `current_provider == Bbc` reuses the
//! provider-named-resume BBC routing (`playback_ops::resume::resume_bbc`):
//! warm on-demand unpauses in place, live rejoins the live edge, and nothing
//! is ever re-resolved by the now-playing title. Bare resume never writes
//! `current_provider`.
use radiobox_common::tool_schemas::PlaybackControlRequestAction;
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::config::Config;
use crate::http::AppError;
use crate::resolve::contracts::{contract, ContractExt};
use crate::server::{BbcContentKind, LastBbc, ServerState};
use crate::spotify::Provider;

use super::execute_playback_control;
use super::tests_common::{spotify_state_with_config, test_config};

fn state_for(resolver_url: String) -> std::sync::Arc<ServerState> {
    ServerState::new(Config {
        resolver_url,
        ..test_config()
    })
    .expect("state")
}

#[tokio::test]
async fn warm_on_demand_bare_resume_unpauses_without_re_resolving() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/paused")))
        .up_to_n_times(1)
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/playing-on-demand")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("unpause/playing")))
        .expect(1)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/tier1")))
        .expect(0)
        .mount(&resolver)
        .await;

    let state = state_for(resolver.uri());
    state
        .playback
        .update_now_playing(|np| {
            np.title = Some("Some Episode Title".to_string());
            np.tier = Some("tier1".to_string());
        })
        .await;
    state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "Some Episode Title".to_string(),
            programme_id: Some("b006qnmr".to_string()),
            episode_pid: Some("m0016abc".to_string()),
            programme_title: Some("The Food Programme".to_string()),
        })
        .await;

    let value = execute_playback_control(&state, PlaybackControlRequestAction::Resume)
        .await
        .expect("resume ok");
    // Same PlaybackEnvelope shape as before (state field present).
    assert_eq!(value["state"], "playing");
    assert_eq!(state.playback.now_playing().await.state, "playing");
}

/// Bare "resume" on a paused live station unpauses it in place: it resumes
/// where it was paused (prod 2026-11-10: a fresh /play skipped the 47 s the
/// pause had lasted). No /play.
#[tokio::test]
async fn live_bare_resume_after_pause_unpauses_in_place() {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/live-radio")))
        .expect(0)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("unpause/playing")))
        .expect(1)
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/paused")))
        .mount(&resolver)
        .await;

    let state = state_for(resolver.uri());
    state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::Live,
            station_or_title: "bbc_radio_four".to_string(),
            programme_id: None,
            episode_pid: None,
            programme_title: None,
        })
        .await;

    execute_playback_control(&state, PlaybackControlRequestAction::Resume)
        .await
        .expect("resume ok");
    resolver.verify().await;
}

#[tokio::test]
async fn live_bare_resume_rejoins_live_edge_by_station() {
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .and(wiremock::matchers::body_partial_json(
            serde_json::json!({"name": "bbc_radio_four"}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/live-radio")))
        .expect(1)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("unpause/playing")))
        .expect(0)
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/playing-live")))
        .mount(&resolver)
        .await;

    let state = state_for(resolver.uri());
    state
        .playback
        .update_now_playing(|np| np.title = Some("Radio 4 now-playing title".to_string()))
        .await;
    state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::Live,
            station_or_title: "bbc_radio_four".to_string(),
            programme_id: None,
            episode_pid: None,
            programme_title: None,
        })
        .await;

    let value = execute_playback_control(&state, PlaybackControlRequestAction::Resume)
        .await
        .expect("resume ok");
    assert_eq!(value["state"], "playing");
}

#[tokio::test]
async fn bare_resume_without_last_bbc_fails() {
    let resolver = MockServer::start().await;
    let state = state_for(resolver.uri());
    let err = execute_playback_control(&state, PlaybackControlRequestAction::Resume)
        .await
        .expect_err("no previous playback");
    match err {
        AppError::PlaybackFailed { message, .. } => {
            assert_eq!(message, "no previous playback to resume")
        }
        other => panic!("unexpected {other:?}"),
    }
}

/// One `GET /programmes/:pid/episodes` entry from the generated contract,
/// varying only pid and resume point.
fn episode_entry(pid: &str, resume_from_s: Option<f64>) -> Value {
    contract("programmes-episodes/plain")["episodes"][0]
        .clone()
        .with_field("episode_pid", json!(pid))
        .with_field("resume_from_s", json!(resume_from_s))
        .with_field("last_played_at", Value::Null)
}

/// Cold on-demand (resolver `/state` idle): bare resume replays the exact
/// remembered episode by pid via `/play/chosen` and seeks to the resolver's
/// `resume_from_s` — never a `/play` title re-resolve.
#[tokio::test]
async fn cold_on_demand_bare_resume_replays_episode_by_pid_and_seeks() {
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/idle")))
        .up_to_n_times(1)
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/playing-on-demand")))
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/programmes/b006qshd/episodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("programmes-episodes/plain").with_field(
                "episodes",
                json!([
                    episode_entry("m0099999", Some(12.0)),
                    episode_entry("m0016abc", Some(300.0)),
                ]),
            ),
        ))
        .expect(1)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/tier1")))
        .expect(0)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play/chosen"))
        .and(body_partial_json(json!({
            "programme_id": "b006qshd",
            "episode_pid": "m0016abc"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            contract("play-chosen/tier1-by-pid").with_field("episode_pid", json!("m0016abc")),
        ))
        .expect(1)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .and(body_partial_json(json!({"position_s": 300})))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("seek/absolute")))
        .expect(1)
        .mount(&resolver)
        .await;

    let state = state_for(resolver.uri());
    state
        .playback
        .update_now_playing(|np| {
            np.title = Some("More or Less".to_string());
            np.tier = Some("tier1".to_string());
        })
        .await;
    state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "More or Less".to_string(),
            programme_id: Some("b006qshd".to_string()),
            episode_pid: Some("m0016abc".to_string()),
            programme_title: Some("More or Less".to_string()),
        })
        .await;

    let value = execute_playback_control(&state, PlaybackControlRequestAction::Resume)
        .await
        .expect("resume ok");
    assert_eq!(value["state"], "playing");
}

/// Bare resume SHALL NOT write `current_provider` (openspec playback
/// §"current_provider") and SHALL NOT defensively pause Spotify — that is
/// provider-named resume's behaviour only. Wire a non-degraded Spotify client
/// so a stray pause would hit the mock. (With `current_provider == Spotify`
/// bare resume goes to the Spotify Web API; that case, and its
/// provider-unchanged check, live in `pause_stop_resume_spotify_mcp_tests`.)
#[tokio::test]
async fn bare_bbc_resume_leaves_current_provider_and_spotify_untouched() {
    let dir = TempDir::new().unwrap();
    let accounts = MockServer::start().await;
    let api = MockServer::start().await;
    let resolver = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/paused")))
        .up_to_n_times(1)
        .mount(&resolver)
        .await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/playing-on-demand")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("unpause/playing")))
        .expect(1)
        .mount(&resolver)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/me/player/pause"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&api)
        .await;

    let state = spotify_state_with_config(
        Config {
            resolver_url: resolver.uri(),
            ..test_config()
        },
        &dir,
        &accounts,
        &api,
    )
    .await;
    state.playback.switch_provider(Provider::Bbc).await;
    state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "The Food Programme".to_string(),
            programme_id: Some("b006qnmr".to_string()),
            episode_pid: Some("m0016abc".to_string()),
            programme_title: Some("The Food Programme".to_string()),
        })
        .await;

    execute_playback_control(&state, PlaybackControlRequestAction::Resume)
        .await
        .expect("resume ok");
    assert_eq!(state.playback.current_provider().await, Provider::Bbc);
}
