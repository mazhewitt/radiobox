//! skill-routing: two BBC claim-phase utterances driven end to end through
//! `/listen`, with the activation record as the route-path witness and
//! wiremock stand-ins for Ollama and the resolver.
//!
//! - "play radio 4 on the bbc" is NOT an anchored station match: the claim
//!   carries no pre-resolved command, so dispatch runs the BBC scoped intent
//!   call.
//! - "play the news" is claimed by the closed generic vocabulary to the BBC
//!   News brand `p002vsmz`, with no picker call and no catalog probe.

mod http_common;

use axum::http::StatusCode;
use http_common::*;
use radiobox_asr_client::proto::asr_server::{Asr, AsrServer};
use radiobox_asr_client::proto::{TranscribeRequest, TranscribeResponse};
use radiobox_common::skill_prompts::BBC_SCOPED_SYSTEM_PROMPT;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{BbcSkill, OrchestratorContext};
use radiobox_voice::skill::{Skill, Utterance};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tonic::{transport::Server, Request as TonicRequest, Response as TonicResponse, Status};
use tower::util::ServiceExt;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// An ASR stub that always transcribes to `transcript`.
struct StubAsr {
    transcript: &'static str,
}

#[tonic::async_trait]
impl Asr for StubAsr {
    async fn transcribe(
        &self,
        _req: TonicRequest<TranscribeRequest>,
    ) -> Result<TonicResponse<TranscribeResponse>, Status> {
        Ok(TonicResponse::new(TranscribeResponse {
            transcript: self.transcript.to_string(),
            dur_ms: 1,
            model_id: "stub".to_string(),
        }))
    }
}

async fn spawn_asr_stub(transcript: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind asr");
    let addr = listener.local_addr().expect("asr addr");
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    tokio::spawn(async move {
        Server::builder()
            .add_service(AsrServer::new(StubAsr { transcript }))
            .serve_with_incoming(incoming)
            .await
            .expect("asr serve");
    });
    format!("http://{addr}")
}

async fn await_activation_json(dir: &std::path::Path) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let mut rd = tokio::fs::read_dir(dir).await.expect("readdir");
        while let Some(e) = rd.next_entry().await.expect("entry") {
            let name = e.file_name().into_string().unwrap();
            if name.ends_with(".json") {
                let bytes = tokio::fs::read(e.path()).await.expect("read json");
                return serde_json::from_slice(&bytes).expect("parse json");
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "activation record never written"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// Restores `OLLAMA_BASE_URL` on drop, so a failed assertion cannot leak the
/// mock URL into the next test in this binary.
struct OllamaEnv(Option<String>);

impl OllamaEnv {
    fn point_at(url: &str) -> Self {
        let previous = std::env::var("OLLAMA_BASE_URL").ok();
        std::env::set_var("OLLAMA_BASE_URL", url);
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

fn listen_config(
    asr_url: String,
    resolver_url: String,
    dir: &tempfile::TempDir,
) -> radiobox_orchestrator::config::Config {
    let mut cfg = test_config();
    cfg.asr_url = asr_url;
    cfg.resolver_url = resolver_url;
    cfg.dry_run = false;
    cfg.skill_picker_enabled = true;
    cfg.activations_enabled = true;
    cfg.activations_dir = dir.path().to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = 400_000;
    cfg
}

async fn listen(cfg: radiobox_orchestrator::config::Config, device: &str) {
    let app = router(ServerState::new(cfg).expect("server state"));
    let response = app
        .oneshot(multipart_listen_request(
            device,
            "RIFFfakeWAVE-payload",
            Some("wakeword"),
            None,
            None,
            None,
        ))
        .await
        .expect("listen response");
    assert_eq!(response.status(), StatusCode::OK);
}

async fn chat_requests(ollama: &MockServer) -> Vec<Value> {
    ollama
        .received_requests()
        .await
        .expect("request recording")
        .into_iter()
        .filter(|r| r.url.path() == "/api/chat")
        .map(|r| serde_json::from_slice(&r.body).expect("chat body is json"))
        .collect()
}

// spec: skill-routing/a-station-phrase-with-a-trailing-clue-is-not-a-regex-station-match
#[tokio::test]
async fn station_phrase_with_a_trailing_bbc_clue_is_keyword_claimed_and_resolved_by_the_scoped_call() {
    const UTTERANCE: &str = "play radio 4 on the bbc";
    let _guard = env_guard();

    // The only Ollama call this turn may make is the BBC scoped intent
    // call; it extracts the live station.
    let ollama = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "message": {
                "role": "assistant",
                "tool_calls": [{
                    "function": {
                        "name": "play_live_radio",
                        "arguments": { "station": "radio 4", "heard_text": UTTERANCE }
                    }
                }]
            },
            "done": true,
            "done_reason": "stop"
        })))
        .mount(&ollama)
        .await;
    let _env = OllamaEnv::point_at(&ollama.uri());

    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .and(body_partial_json(
            json!({ "kind": "live_radio", "name": "bbc_radio_fourfm" }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/live-radio")))
        .expect(1)
        .mount(&resolver)
        .await;

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg = listen_config(spawn_asr_stub(UTTERANCE).await, resolver.uri(), &tmp);

    // THEN the anchored station vocabulary does NOT match: the claim is
    // the `bbc` keyword claim, carrying no pre-resolved station.
    let ctx = OrchestratorContext::new(ServerState::new(cfg.clone()).expect("ctx state"));
    let claim = BbcSkill::new()
        .claim(&ctx, &Utterance::text(UTTERANCE))
        .await
        .expect("BbcSkill must claim an utterance naming the bbc");
    assert!(
        claim.stored_resolved.is_none(),
        "a trailing clue must take the phrase out of the anchored station vocabulary"
    );
    assert_eq!(claim.diagnostic.as_deref(), Some("bbc-keyword"));

    // AND the turn is claimed to BbcSkill and resolves via the scoped call.
    listen(cfg, "rb-bbc-trailing-clue").await;
    let parsed = await_activation_json(tmp.path()).await;
    assert_eq!(parsed["routing"]["route_path"], json!("claimed"), "{parsed}");
    assert_eq!(parsed["intent"]["skill"], json!("bbc"), "{parsed}");
    assert!(parsed["routing"]["picker_pick"].is_null(), "{parsed}");

    let chats = chat_requests(&ollama).await;
    assert_eq!(chats.len(), 1, "exactly one LLM call: the BBC scoped one");
    assert_eq!(
        chats[0]["messages"][0]["content"],
        json!(BBC_SCOPED_SYSTEM_PROMPT),
        "the one LLM call must be the BBC scoped intent call"
    );
}

// spec: skill-routing/play-the-news-plays-the-news-bulletin
#[tokio::test]
async fn play_the_news_claims_the_news_brand_without_the_picker_or_the_probe() {
    const UTTERANCE: &str = "play the news";
    let _guard = env_guard();

    // A picker-backing "ollama" that would answer if consulted; the
    // assertion is on the request count.
    let ollama = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "message": { "content": "llm-fallthrough" }
        })))
        .mount(&ollama)
        .await;
    let _env = OllamaEnv::point_at(&ollama.uri());

    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/catalog/match"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(contract("catalog-match/programmes-index")),
        )
        .expect(0)
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .and(body_partial_json(json!({ "kind": "audio", "name": "p002vsmz" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/tier1")))
        .expect(1)
        .mount(&resolver)
        .await;

    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg = listen_config(spawn_asr_stub(UTTERANCE).await, resolver.uri(), &tmp);
    listen(cfg, "rb-bbc-the-news").await;

    // THEN the claim resolves to the BBC News brand p002vsmz (the resolver
    // `/play` mock only matches that name and expects exactly one call).
    let parsed = await_activation_json(tmp.path()).await;
    assert_eq!(parsed["routing"]["route_path"], json!("claimed"), "{parsed}");
    assert_eq!(parsed["intent"]["skill"], json!("bbc"), "{parsed}");
    assert!(parsed["routing"]["picker_pick"].is_null(), "{parsed}");
    let plays: Vec<Value> = resolver
        .received_requests()
        .await
        .expect("request recording")
        .into_iter()
        .filter(|r| r.url.path() == "/play")
        .map(|r| serde_json::from_slice(&r.body).expect("play body is json"))
        .collect();
    assert_eq!(plays.len(), 1, "{plays:?}");
    assert_eq!(plays[0]["name"], json!("p002vsmz"));

    // AND no skill-picker LLM call is issued.
    assert_eq!(chat_requests(&ollama).await.len(), 0, "the picker must never be invoked");

    // AND the catalog probe is never consulted.
    let probes = resolver
        .received_requests()
        .await
        .expect("request recording")
        .into_iter()
        .filter(|r| r.url.path() == "/catalog/match")
        .count();
    assert_eq!(probes, 0, "the catalog probe must never be consulted");
}
