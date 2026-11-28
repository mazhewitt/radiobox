//! The Kev ranker probe, end to end on `GET /health` (openspec change
//! `kev-ranker`, tasks 6.1 and 6.2): the real background loop
//! (`run_ranker_probe_for` on the Kev backend) runs against an in-process Kev
//! stub serving `/v1/models` and `/v1/systemone`, writes into the
//! `ServerState` probe cache, and the `ranker` block of `/health` is read
//! afterwards. Replies are the recorded fixture rows.

mod http_common;

use std::time::{Duration, Instant};

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::ranker_backend::{KevSettings, RankerBackend};
use radiobox_orchestrator::ranker_bands::RankerBands;
use radiobox_orchestrator::ranker_probe::run_ranker_probe_for;
use radiobox_orchestrator::server::ServerState;
use radiobox_voice::VoiceConfig;
use serde_json::{json, Value};
use tower::util::ServiceExt;

/// The temperature the orchestrator is configured for (`RADIOBOX_KEV_TEMPERATURE`).
const CONFIGURED: f64 = 2.41;
/// What Kev's `/v1/models` reports on the Studio (2026-11-26).
const SERVED: f64 = 2.406050072164233;
/// "the archers": Kev chose "The Archers", which is also a probe candidate.
const PICKS_A_PROBE_TITLE: &str = "case11-order0";
/// "nioni.": Kev chose `none`.
const NONE_ROW: &str = "case09-order0";

fn fixture_response(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../radiobox-voice/tests/fixtures/kev-ranker")
        .join(format!("{name}.json"));
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    let row: Value = serde_json::from_str(&raw).expect("fixture JSON");
    row["response"].clone()
}

enum Rank {
    Row(&'static str),
    Raw(&'static str),
}

/// A Kev stub serving `served` on `/v1/models` and `rank` on `/v1/systemone`.
async fn spawn_kev(served: f64, rank: Rank) -> TestServer {
    let entry = |name: &str| {
        json!({ "name": name, "temperature": served, "run": "runs/kev-4b",
                "base": "Qwen/Qwen3.5-4B-Base", "backend": "mlx", "dtype": "bfloat16" })
    };
    let models = json!({ "models": [entry("kev-latest"), entry("jev-latest")] });
    let (body, raw) = match rank {
        Rank::Row(row) => (Some(fixture_response(row)), None),
        Rank::Raw(raw) => (None, Some(raw)),
    };
    let app = Router::new()
        .route(
            "/v1/models",
            get(move || {
                let models = models.clone();
                async move { Json(models) }
            }),
        )
        .route(
            "/v1/systemone",
            post(move || {
                let body = body.clone();
                async move {
                    match body {
                        Some(b) => Json(b).into_response(),
                        None => (StatusCode::OK, raw.unwrap_or_default()).into_response(),
                    }
                }
            }),
        );
    spawn_server(app).await
}

/// Run one tick of the real probe loop on the Kev backend at `kev_url`, wait
/// (bounded poll) until the ranker cache is written, then read `/health`.
async fn health_after_one_kev_probe(kev_url: &str) -> Value {
    let state = ServerState::new(test_config()).expect("server state");
    let backend = RankerBackend::Kev(KevSettings {
        url: kev_url.to_string(),
        timeout: Duration::from_millis(1000),
        bands: RankerBands::default(),
        temperature: CONFIGURED,
    });
    // The tool-call half always uses Ollama; point it nowhere.
    let dead_ollama = VoiceConfig {
        ollama_base_url: "http://127.0.0.1:1".to_string(),
        model: "gemma4:e4b".to_string(),
        keep_alive: "1m".to_string(),
        request_timeout_secs: 2,
    };
    let handle = tokio::spawn(run_ranker_probe_for(
        backend,
        dead_ollama,
        state.ranker_probe.clone(),
        state.tool_call_probe.clone(),
        Duration::from_millis(1),
        Duration::from_secs(3600),
    ));
    let deadline = Instant::now() + Duration::from_secs(30);
    while state.ranker_probe.snapshot().await.is_none() {
        assert!(
            Instant::now() < deadline,
            "the probe loop never recorded a result"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    handle.abort();

    let response = router(state)
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("response");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "a degraded probe never flips /health"
    );
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    serde_json::from_slice(&body).expect("json")
}

#[track_caller]
fn degraded_reason(health: &Value) -> String {
    assert_eq!(health["ranker"]["status"], json!("degraded"), "{health}");
    assert!(health["ranker"]["last_probe_at"].is_string(), "{health}");
    health["ranker"]["reason"]
        .as_str()
        .unwrap_or_else(|| panic!("a degraded ranker carries a reason: {health}"))
        .to_string()
}

/// Kev chose a listed title and serves at the configured temperature (2.406
/// served is 2.41 to within 0.01): healthy, stamped, no reason.
// spec: content-resolution/a-working-ranker-reports-healthy
#[tokio::test]
async fn a_kev_choosing_a_probe_title_at_the_configured_temperature_reads_ok_on_health() {
    let kev = spawn_kev(SERVED, Rank::Row(PICKS_A_PROBE_TITLE)).await;
    let health = health_after_one_kev_probe(&kev.base_url).await;
    assert_eq!(health["ranker"]["status"], json!("ok"), "{health}");
    assert!(health["ranker"]["last_probe_at"].is_string(), "{health}");
    assert!(health["ranker"].get("reason").is_none(), "{health}");
}

/// Nothing listens: degraded, the reason names the transport failure.
// spec: content-resolution/an-unreachable-ranker-reports-degraded-not-silence
#[tokio::test]
async fn an_unreachable_kev_reads_degraded_on_health_naming_the_transport_failure() {
    let health = health_after_one_kev_probe("http://127.0.0.1:1").await;
    let reason = degraded_reason(&health);
    assert!(
        reason.contains("ranker unreachable") && reason.contains("/v1/systemone"),
        "{reason}"
    );
}

/// Kev answered, but wrongly (`none` on the unambiguous probe query, or a body
/// that does not parse): degraded, and the reason does not read as the
/// transport failure.
// spec: content-resolution/a-responding-but-broken-ranker-is-distinguished-from-an-unreachable-one
#[tokio::test]
async fn a_kev_that_answers_wrong_reads_degraded_on_health_distinctly_from_an_unreachable_one() {
    let unreachable = degraded_reason(&health_after_one_kev_probe("http://127.0.0.1:1").await);
    for (case, rank, expected) in [
        ("none", Rank::Row(NONE_ROW), "no match"),
        ("malformed", Rank::Raw("not json at all"), "malformed"),
    ] {
        let kev = spawn_kev(SERVED, rank).await;
        let reason = degraded_reason(&health_after_one_kev_probe(&kev.base_url).await);
        assert!(reason.contains(expected), "{case}: {reason}");
        assert!(!reason.contains("unreachable"), "{case}: {reason}");
        assert_ne!(reason, unreachable, "{case}");
    }
}

/// Kev answers correctly but serves at 2.30 with 2.41 configured: degraded,
/// and the reason names both temperatures.
// spec: content-resolution/a-ranker-serving-at-the-wrong-temperature-reports-degraded
#[tokio::test]
async fn a_kev_serving_at_the_wrong_temperature_reads_degraded_on_health_naming_both() {
    let kev = spawn_kev(2.30, Rank::Row(PICKS_A_PROBE_TITLE)).await;
    let reason = degraded_reason(&health_after_one_kev_probe(&kev.base_url).await);
    assert!(
        reason.contains("temperature") && reason.contains("2.3") && reason.contains("2.41"),
        "{reason}"
    );
}
