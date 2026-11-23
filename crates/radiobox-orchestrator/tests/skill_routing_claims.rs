//! skill-routing: regex-claimed turns driven end to end through `/listen`
//! with the production router (picker enabled, backed by a wiremock
//! "ollama" that would answer `maths`). Each test asserts the claim at the
//! skill, then the activation record's `route_path` / `intent.skill` and
//! the number of LLM requests issued.

mod http_common;

use std::sync::Arc;

use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::{BbcContentKind, LastBbc, ServerState};
use radiobox_orchestrator::skills::{
    BbcSkill, OrchestratorContext, PlaybackControlSkill, SpotifySkill,
};
use radiobox_orchestrator::spotify::Provider;
use radiobox_voice::skill::{Skill, Utterance};
use radiobox_voice::ResolvedPlayable;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct StubAsr {
    transcript: String,
}

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: self.transcript.clone(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub(transcript: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr");
    let addr = listener.local_addr().expect("asr addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    let stub = StubAsr {
        transcript: transcript.to_string(),
    };
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(stub))
            .serve_with_incoming(incoming)
            .await
            .expect("asr serve");
    });
    format!("http://{addr}")
}

async fn await_activation_json(dir: &std::path::Path) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let mut rd = tokio::fs::read_dir(dir).await.expect("readdir");
        while let Some(e) = rd.next_entry().await.expect("entry") {
            let name = e.file_name().into_string().unwrap();
            if name.ends_with(".json") {
                let bytes = tokio::fs::read(e.path()).await.expect("read json");
                if let Ok(v) = serde_json::from_slice(&bytes) {
                    return v;
                }
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "activation record never written"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// A picker-backing "ollama" that answers `maths` to every chat request.
async fn maths_answering_ollama() -> MockServer {
    let ollama = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "message": { "content": "maths" }
        })))
        .mount(&ollama)
        .await;
    ollama
}

async fn chat_requests(ollama: &MockServer) -> usize {
    ollama
        .received_requests()
        .await
        .expect("request recording")
        .into_iter()
        .filter(|r| r.url.path() == "/api/chat")
        .count()
}

async fn listen_config(transcript: &str, resolver_url: String, dir: &tempfile::TempDir) -> Config {
    let mut cfg = test_config();
    cfg.asr_url = spawn_asr_stub(transcript).await;
    cfg.resolver_url = resolver_url;
    cfg.dry_run = false;
    cfg.skill_picker_enabled = true;
    cfg.activations_enabled = true;
    cfg.activations_dir = dir.path().to_path_buf();
    cfg
}

/// Posts one `/listen` turn against `state` and returns its activation
/// record. The HTTP status reflects how the dispatch went against the stub
/// resolver, not how the turn was routed, so it is not asserted here.
async fn listen_once(state: Arc<ServerState>, dir: &tempfile::TempDir) -> Value {
    let _response = router(state)
        .oneshot(multipart_listen_request(
            "rb-skill-routing-claims",
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    await_activation_json(dir.path()).await
}

/// Points `OLLAMA_BASE_URL` at `ollama` for the life of the guard.
struct OllamaEnv(Option<String>);

impl OllamaEnv {
    fn set(ollama: &MockServer) -> Self {
        let previous = std::env::var("OLLAMA_BASE_URL").ok();
        std::env::set_var("OLLAMA_BASE_URL", ollama.uri());
        Self(previous)
    }
}

impl Drop for OllamaEnv {
    fn drop(&mut self) {
        match self.0.take() {
            Some(prev) => std::env::set_var("OLLAMA_BASE_URL", prev),
            None => std::env::remove_var("OLLAMA_BASE_URL"),
        }
    }
}

// spec: skill-routing/bare-stop-never-routes-to-maths
#[tokio::test]
async fn bare_stop_while_playing_is_claimed_by_playback_control_and_never_reaches_the_picker() {
    let _guard = env_guard();
    let ollama = maths_answering_ollama().await;
    let _env = OllamaEnv::set(&ollama);
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/playing-live")))
        .mount(&resolver)
        .await;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg = listen_config("stop", resolver.uri(), &tmp).await;

    let state = ServerState::new(cfg).expect("state");
    state.playback.switch_provider(Provider::Bbc).await;
    let ctx = OrchestratorContext::new(state.clone());
    assert!(
        PlaybackControlSkill::new()
            .claim(&ctx, &Utterance::text("stop"))
            .await
            .is_some(),
        "PlaybackControlSkill must claim a bare 'stop'"
    );

    let parsed = listen_once(state, &tmp).await;
    assert_eq!(parsed["routing"]["route_path"], json!("claimed"), "{parsed}");
    assert_eq!(parsed["intent"]["skill"], json!("playback-control"), "{parsed}");
    assert!(parsed["routing"]["picker_pick"].is_null(), "{parsed}");
    assert_eq!(chat_requests(&ollama).await, 0, "the picker must never be invoked");
}

// spec: skill-routing/on-spotify-clue-claims-to-spotify
#[tokio::test]
async fn on_spotify_clue_is_claimed_by_spotify_with_no_picker_call() {
    let _guard = env_guard();
    let ollama = maths_answering_ollama().await;
    let _env = OllamaEnv::set(&ollama);
    let resolver = MockServer::start().await;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let utterance = "play taylor swift on spotify";
    let cfg = listen_config(utterance, resolver.uri(), &tmp).await;

    let state = ServerState::new(cfg).expect("state");
    let ctx = OrchestratorContext::new(state.clone());
    let spotify = SpotifySkill::new(state.spotify_client.clone(), state.playback.clone());
    assert!(
        spotify.claim(&ctx, &Utterance::text(utterance)).await.is_some(),
        "SpotifySkill must claim an 'on spotify' utterance"
    );

    let parsed = listen_once(state, &tmp).await;
    assert_eq!(parsed["routing"]["route_path"], json!("claimed"), "{parsed}");
    assert!(parsed["routing"]["picker_pick"].is_null(), "{parsed}");
    assert_eq!(chat_requests(&ollama).await, 0, "no skill-picker LLM call");
}

// spec: skill-routing/bbc-keyword-beats-spotify-music-account-noun
#[tokio::test]
async fn bbc_keyword_with_spotify_noun_is_claimed_by_bbc_and_recorded_as_bbc() {
    let _guard = env_guard();
    let ollama = maths_answering_ollama().await;
    let _env = OllamaEnv::set(&ollama);
    let resolver = MockServer::start().await;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let utterance = "play that BBC track about climate";
    let cfg = listen_config(utterance, resolver.uri(), &tmp).await;

    let state = ServerState::new(cfg).expect("state");
    let ctx = OrchestratorContext::new(state.clone());
    assert!(
        BbcSkill::new().claim(&ctx, &Utterance::text(utterance)).await.is_some(),
        "BbcSkill must claim an utterance naming the BBC"
    );

    let parsed = listen_once(state, &tmp).await;
    assert_eq!(parsed["routing"]["route_path"], json!("claimed"), "{parsed}");
    assert_eq!(parsed["intent"]["skill"], json!("bbc"), "{parsed}");
}

// spec: skill-routing/bare-stepping-phrase-claims-bbc-while-a-bbc-programme-is-current
#[tokio::test]
async fn bare_stepping_phrase_is_claimed_by_bbc_while_more_or_less_is_current() {
    let _guard = env_guard();
    let ollama = maths_answering_ollama().await;
    let _env = OllamaEnv::set(&ollama);
    let resolver = MockServer::start().await;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let utterance = "play the one before";
    let cfg = listen_config(utterance, resolver.uri(), &tmp).await;

    let state = ServerState::new(cfg).expect("state");
    state.playback.switch_provider(Provider::Bbc).await;
    state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "More or Less".to_string(),
            programme_id: Some("b006qshd".to_string()),
            episode_pid: Some("m0024abc".to_string()),
            programme_title: Some("More or Less".to_string()),
        })
        .await;
    let ctx = OrchestratorContext::new(state.clone());
    let claim = BbcSkill::new()
        .claim(&ctx, &Utterance::text(utterance))
        .await
        .expect("BbcSkill must claim a bare stepping phrase while BBC on-demand is current");
    match claim.stored_resolved.map(|r| r.playable) {
        Some(ResolvedPlayable::Audio { name, episode }) => {
            assert_eq!(name, "More or Less");
            assert_eq!(episode.as_deref(), Some("before"));
        }
        other => panic!("expected a pre-resolved play_audio, got {other:?}"),
    }

    let parsed = listen_once(state, &tmp).await;
    assert_eq!(parsed["routing"]["route_path"], json!("claimed"), "{parsed}");
    assert_eq!(parsed["intent"]["skill"], json!("bbc"), "{parsed}");
    assert_eq!(chat_requests(&ollama).await, 0, "no LLM call is issued");
}

// spec: skill-routing/back-to-live-does-not-trigger-a-bbc-live-station-claim
#[tokio::test]
async fn back_to_live_on_radio_4_seeks_to_the_live_edge_instead_of_a_fresh_live_play() {
    let _guard = env_guard();
    let ollama = maths_answering_ollama().await;
    let _env = OllamaEnv::set(&ollama);
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/playing-live")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("seek/live-edge")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/live-radio")))
        .mount(&resolver)
        .await;
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg = listen_config("back to live", resolver.uri(), &tmp).await;

    let state = ServerState::new(cfg).expect("state");
    state.playback.switch_provider(Provider::Bbc).await;
    state
        .playback
        .remember_bbc(LastBbc {
            kind: BbcContentKind::Live,
            station_or_title: "bbc_radio_fourfm".to_string(),
            programme_id: None,
            episode_pid: None,
            programme_title: None,
        })
        .await;

    let parsed = listen_once(state, &tmp).await;
    assert_eq!(parsed["routing"]["route_path"], json!("claimed"), "{parsed}");
    assert_eq!(parsed["intent"]["skill"], json!("playback-control"), "{parsed}");

    let requests = resolver.received_requests().await.expect("request recording");
    let seeks = requests
        .iter()
        .filter(|r| r.url.path() == "/seek")
        .map(|r| serde_json::from_slice::<Value>(&r.body).expect("seek body"))
        .collect::<Vec<_>>();
    assert_eq!(seeks.len(), 1, "exactly one back-to-live seek: {seeks:?}");
    assert_eq!(seeks[0]["mode"], json!("live_edge"), "{seeks:?}");
    assert_eq!(
        requests.iter().filter(|r| r.url.path() == "/play").count(),
        0,
        "back to live must not start a fresh live-radio play"
    );
    assert_eq!(chat_requests(&ollama).await, 0, "no picker or aggregator call");
}
