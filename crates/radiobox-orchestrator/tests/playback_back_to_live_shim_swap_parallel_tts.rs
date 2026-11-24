//! playback: "back to live" while BBC live radio plays on the rewind shim.
//! The voice path POSTs `{mode: live_edge}` to the resolver's `/seek` and
//! speaks "returning to live" through Piper at the same time; the MCP path
//! makes the same `/seek` call with no Piper TTS. Resolver and Piper are axum
//! stand-ins that record every request; on the voice path both handlers meet
//! at a barrier, which only opens when the two requests are in flight
//! together. The resolver half (kill the shim mpv, respawn on the master URL)
//! is pinned in resolver/tests/unit/playback-behaviour/liveShim.test.ts.

mod http_common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::resolve::contracts::contract;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{OrchestratorContext, PlaybackControlSkill};
use radiobox_orchestrator::spotify::Provider;
use radiobox_voice::skill::{Skill, Utterance};
use serde_json::{json, Value};
use tokio::sync::Barrier;
use tower::util::ServiceExt;

type Requests = Arc<Mutex<Vec<(String, Value)>>>;

/// Shared by the resolver and Piper stand-ins: what each received, and an
/// optional rendezvous both `/seek` and `/speak` must reach before answering.
#[derive(Clone)]
struct Stubs {
    requests: Requests,
    rendezvous: Option<Arc<Barrier>>,
    met: Arc<Mutex<Vec<&'static str>>>,
}

impl Stubs {
    /// Wait at the rendezvous (if any) under a bounded deadline; record
    /// `who` only when the other request arrived while this one was open.
    async fn meet(&self, who: &'static str) {
        if let Some(barrier) = &self.rendezvous {
            if tokio::time::timeout(Duration::from_secs(5), barrier.wait())
                .await
                .is_ok()
            {
                self.met.lock().unwrap().push(who);
            }
        }
    }
}

async fn spawn_stubs(rendezvous: bool) -> (TestServer, TestServer, Stubs) {
    let stubs = Stubs {
        requests: Arc::new(Mutex::new(Vec::new())),
        rendezvous: rendezvous.then(|| Arc::new(Barrier::new(2))),
        met: Arc::new(Mutex::new(Vec::new())),
    };
    let resolver = Router::new()
        .route(
            "/state",
            get(|State(s): State<Stubs>| async move {
                s.requests.lock().unwrap().push(("/state".to_string(), Value::Null));
                Json(contract("state/playing-live"))
            }),
        )
        .route(
            "/seek",
            post(|State(s): State<Stubs>, Json(body): Json<Value>| async move {
                s.requests.lock().unwrap().push(("/seek".to_string(), body));
                s.meet("seek").await;
                Json(contract("seek/live-edge"))
            }),
        )
        .route(
            "/unpause",
            post(|State(s): State<Stubs>| async move {
                s.requests.lock().unwrap().push(("/unpause".to_string(), Value::Null));
                Json(contract("unpause/playing"))
            }),
        )
        .with_state(stubs.clone());
    let piper = Router::new()
        .route(
            "/speak",
            post(|State(s): State<Stubs>, Json(body): Json<Value>| async move {
                s.requests.lock().unwrap().push(("/speak".to_string(), body));
                s.meet("speak").await;
                Json(json!({
                    "success": true,
                    "duration_ms": 500,
                    "audio_out": "default",
                    "voice": "en_GB-northern_english_male-medium",
                    "chars": 17,
                }))
            }),
        )
        .with_state(stubs.clone());
    (spawn_server(resolver).await, spawn_server(piper).await, stubs)
}

/// TTS on, pointed at the Piper stand-in; the satellite is unreachable so a
/// canned phrase falls back to Piper.
fn config(resolver_url: String, tts_url: String) -> Config {
    let mut cfg = test_config();
    cfg.dry_run = false;
    cfg.resolver_url = resolver_url;
    cfg.tts_url = tts_url;
    cfg.tts_enabled = true;
    cfg
}

fn sent(stubs: &Stubs, path: &str) -> Vec<Value> {
    stubs
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|(p, _)| p == path)
        .map(|(_, body)| body.clone())
        .collect()
}

// spec: playback/back-to-live-while-playing-bbc-live-swaps-from-shim-to-master-url
#[tokio::test]
async fn back_to_live_on_the_shim_seeks_live_edge_with_parallel_tts_by_voice_and_without_tts_by_mcp() {
    let _guard = env_guard();

    // ── Voice: the skill dispatches PlaybackAction::BackToLive ──
    let (resolver, piper, stubs) = spawn_stubs(true).await;
    let state = ServerState::new(config(resolver.base_url.clone(), piper.base_url.clone()))
        .expect("state");
    state.playback.switch_provider(Provider::Bbc).await;
    let ctx = OrchestratorContext::new(state);
    let skill = PlaybackControlSkill::new();
    let utt = Utterance::text("back to live");
    let claim = skill.claim(&ctx, &utt).await.expect("skill claims back to live");
    let outcome = skill.dispatch(&ctx, &utt, claim).await.expect("outcome");

    // THEN the orchestrator POSTs {mode: live_edge} to /seek.
    assert_eq!(sent(&stubs, "/seek"), vec![json!({ "mode": "live_edge" })]);
    // AND speaks "returning to live" through Piper, in flight together with the seek.
    let speaks = sent(&stubs, "/speak");
    assert_eq!(speaks.len(), 1, "{speaks:?}");
    assert_eq!(speaks[0]["text"], json!("returning to live"), "{speaks:?}");
    let mut met = stubs.met.lock().unwrap().clone();
    met.sort();
    assert_eq!(met, vec!["seek", "speak"], "TTS and /seek must run in parallel");
    // AND the result reports the swap with the TTS diagnostic.
    assert_eq!(outcome.result["action"], json!("back_to_live"), "{}", outcome.result);
    assert_eq!(outcome.result["provider"], json!("bbc"), "{}", outcome.result);
    assert_eq!(outcome.result["kind"], json!("live"), "{}", outcome.result);
    assert_eq!(outcome.result["swapped"], json!(true), "{}", outcome.result);
    assert!(outcome.result["tts"].is_object(), "{}", outcome.result);
    // AND the outcome's confirmation is null.
    assert!(outcome.confirmation.is_none(), "{:?}", outcome.confirmation);

    // ── MCP: POST {action: back_to_live} ──
    let (resolver, piper, stubs) = spawn_stubs(false).await;
    let state = ServerState::new(config(resolver.base_url.clone(), piper.base_url.clone()))
        .expect("state");
    state.playback.switch_provider(Provider::Bbc).await;
    let request = Request::builder()
        .method("POST")
        .uri("/mcp/tools/playback_control")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({ "action": "back_to_live", "heard_text": "back to live" }).to_string(),
        ))
        .expect("request");
    let response = router(state).oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let body: Value = serde_json::from_slice(&bytes).expect("json body");
    assert_eq!(status, StatusCode::OK, "{body}");

    assert_eq!(sent(&stubs, "/seek"), vec![json!({ "mode": "live_edge" })]);
    assert!(sent(&stubs, "/speak").is_empty(), "MCP path speaks no Piper TTS");
    assert_eq!(body["ok"], json!(true), "{body}");
    assert_eq!(body["tool"], json!("playback_control"), "{body}");
    assert_eq!(body["error"], Value::Null, "{body}");
    assert_eq!(
        body["result"],
        json!({ "action": "back_to_live", "provider": "bbc", "kind": "live", "swapped": true }),
        "{body}"
    );
    assert!(body["result"].get("tts").is_none(), "{body}");
}
