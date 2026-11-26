//! The Kev ranker probe against an in-process Kev stub serving `/v1/models`
//! and `/v1/systemone` (tasks 6.1 and 6.2). Replies come from the recorded
//! fixture rows; nothing here needs a network or a real Kev.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use super::*;
use crate::ranker_bands::RankerBands;
use crate::ranker_probe::{run_ranker_probe_for, RankerProbeState, ToolCallProbeState};

/// What Kev's `/v1/models` reports on the Studio (2026-11-26).
const SERVED_TEMPERATURE: f64 = 2.406050072164233;

/// "the archers": Kev chose "The Archers", which is also a probe candidate.
const PICKS_THE_ARCHERS: &str = "case11-order0";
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

/// A `/v1/models` body modelled on the real one: two entries for the same
/// checkpoint, the probe reads the first.
fn models_body(temperature: f64) -> Value {
    let entry = |name: &str| {
        json!({
            "name": name,
            "temperature": temperature,
            "run": "runs/kev-4b",
            "base": "Qwen/Qwen3.5-4B-Base",
            "backend": "mlx",
            "dtype": "bfloat16"
        })
    };
    json!({ "models": [entry("kev-latest"), entry("jev-latest")] })
}

enum Models {
    Body(Value),
    Status(StatusCode),
}

enum Rank {
    Body(Value),
    Raw(&'static str),
}

struct Stub {
    url: String,
    rank_calls: Arc<AtomicUsize>,
}

async fn spawn_kev(models: Models, rank: Rank) -> Stub {
    let rank_calls = Arc::new(AtomicUsize::new(0));
    let seen = rank_calls.clone();
    let models = Arc::new(models);
    let rank = Arc::new(rank);
    let app = Router::new()
        .route(
            "/v1/models",
            get(move || {
                let models = models.clone();
                async move {
                    match &*models {
                        Models::Body(b) => Json(b.clone()).into_response(),
                        Models::Status(s) => (*s, "unavailable").into_response(),
                    }
                }
            }),
        )
        .route(
            "/v1/systemone",
            post(move || {
                let rank = rank.clone();
                let seen = seen.clone();
                async move {
                    seen.fetch_add(1, Ordering::SeqCst);
                    match &*rank {
                        Rank::Body(b) => Json(b.clone()).into_response(),
                        Rank::Raw(s) => (StatusCode::OK, *s).into_response(),
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    Stub {
        url: format!("http://{addr}"),
        rank_calls,
    }
}

fn kev(url: &str, temperature: f64) -> KevSettings {
    KevSettings {
        url: url.to_string(),
        timeout: Duration::from_millis(1000),
        bands: RankerBands::default(),
        temperature,
    }
}

fn reason(result: &RankerProbeResult) -> String {
    assert!(!result.ok, "expected a degraded probe, got {result:?}");
    result
        .reason
        .clone()
        .expect("a degraded probe carries a reason")
}

#[tokio::test]
async fn a_kev_title_at_any_probability_is_ok() {
    let stub = spawn_kev(
        Models::Body(models_body(SERVED_TEMPERATURE)),
        Rank::Body(fixture_response(PICKS_THE_ARCHERS)),
    )
    .await;
    let result = probe_kev_once(&kev(&stub.url, 2.41)).await;
    assert!(result.ok, "expected ok, got {result:?}");
    assert!(result.reason.is_none());
    assert_eq!(stub.rank_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_served_temperature_of_2_406_with_2_41_configured_is_ok() {
    let stub = spawn_kev(
        Models::Body(models_body(2.406050072164233)),
        Rank::Body(fixture_response(PICKS_THE_ARCHERS)),
    )
    .await;
    let result = probe_kev_once(&kev(&stub.url, 2.41)).await;
    assert!(result.ok, "2.406 is 2.41 rounded; got {result:?}");
}

#[tokio::test]
async fn kev_choosing_none_is_degraded_no_match() {
    let stub = spawn_kev(
        Models::Body(models_body(SERVED_TEMPERATURE)),
        Rank::Body(fixture_response(NONE_ROW)),
    )
    .await;
    let reason = reason(&probe_kev_once(&kev(&stub.url, 2.41)).await);
    assert!(reason.contains("no match"), "got: {reason}");
}

#[tokio::test]
async fn a_malformed_kev_reply_is_degraded() {
    let stub = spawn_kev(
        Models::Body(models_body(SERVED_TEMPERATURE)),
        Rank::Raw("not json at all"),
    )
    .await;
    let reason = reason(&probe_kev_once(&kev(&stub.url, 2.41)).await);
    assert!(reason.contains("malformed"), "got: {reason}");
}

#[tokio::test]
async fn an_unreachable_kev_is_degraded_naming_the_transport_error() {
    // Port 1 is privileged and always refused.
    let reason = reason(&probe_kev_once(&kev("http://127.0.0.1:1", 2.41)).await);
    assert!(
        reason.contains("ranker unreachable") && reason.contains("/v1/systemone"),
        "got: {reason}"
    );
}

#[tokio::test]
async fn an_unreachable_v1_models_is_degraded() {
    let reason = reason(&probe_kev_once(&kev("http://127.0.0.1:1", 2.41)).await);
    assert!(
        reason.contains("/v1/models") && reason.contains("unreachable"),
        "got: {reason}"
    );
}

#[tokio::test]
async fn a_failing_v1_models_is_degraded_even_when_ranking_works() {
    let stub = spawn_kev(
        Models::Status(StatusCode::SERVICE_UNAVAILABLE),
        Rank::Body(fixture_response(PICKS_THE_ARCHERS)),
    )
    .await;
    let reason = reason(&probe_kev_once(&kev(&stub.url, 2.41)).await);
    assert!(reason.contains("/v1/models"), "got: {reason}");
    assert_eq!(
        stub.rank_calls.load(Ordering::SeqCst),
        1,
        "ranking still probed"
    );
}

#[tokio::test]
async fn a_v1_models_body_without_a_temperature_is_degraded() {
    let stub = spawn_kev(
        Models::Body(json!({ "models": [] })),
        Rank::Body(fixture_response(PICKS_THE_ARCHERS)),
    )
    .await;
    let reason = reason(&probe_kev_once(&kev(&stub.url, 2.41)).await);
    assert!(
        reason.contains("/v1/models") && reason.contains("malformed"),
        "got: {reason}"
    );
}

#[tokio::test]
async fn a_served_temperature_of_2_30_with_2_41_configured_is_degraded_naming_both() {
    let stub = spawn_kev(
        Models::Body(models_body(2.30)),
        Rank::Body(fixture_response(PICKS_THE_ARCHERS)),
    )
    .await;
    let reason = reason(&probe_kev_once(&kev(&stub.url, 2.41)).await);
    assert!(
        reason.contains("temperature") && reason.contains("2.3") && reason.contains("2.41"),
        "got: {reason}"
    );
}

/// The Ollama config points nowhere: a Kev backend that probed Gemma would be
/// degraded here.
fn dead_ollama() -> VoiceConfig {
    VoiceConfig {
        ollama_base_url: "http://127.0.0.1:1".to_string(),
        model: "gemma4:e4b".to_string(),
        keep_alive: "1m".to_string(),
        request_timeout_secs: 2,
    }
}

#[tokio::test]
async fn the_kev_backend_probes_kev_not_gemma() {
    let stub = spawn_kev(
        Models::Body(models_body(SERVED_TEMPERATURE)),
        Rank::Body(fixture_response(PICKS_THE_ARCHERS)),
    )
    .await;
    let backend = RankerBackend::Kev(kev(&stub.url, 2.41));
    let result = probe_backend_once(&backend, &dead_ollama()).await;
    assert!(result.ok, "Kev answered; got {result:?}");
    assert_eq!(stub.rank_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn the_background_loop_probes_the_configured_kev_backend() {
    let stub = spawn_kev(
        Models::Body(models_body(SERVED_TEMPERATURE)),
        Rank::Body(fixture_response(PICKS_THE_ARCHERS)),
    )
    .await;
    let ranker = Arc::new(RankerProbeState::default());
    let tool_call = Arc::new(ToolCallProbeState::default());
    let handle = tokio::spawn(run_ranker_probe_for(
        RankerBackend::Kev(kev(&stub.url, 2.41)),
        dead_ollama(),
        ranker.clone(),
        tool_call.clone(),
        Duration::from_millis(10),
        Duration::from_secs(3600),
    ));
    let mut tool_snap = None;
    for _ in 0..200 {
        if let Some(s) = tool_call.snapshot().await {
            tool_snap = Some(s);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    handle.abort();
    let snap = ranker.snapshot().await.expect("the ranker probe ran");
    assert!(snap.ok, "Kev answered; got {snap:?}");
    // The tool-call probe still uses the Ollama config, which is dead here.
    let tool_snap = tool_snap.expect("the tool-call probe ran on the same tick");
    assert!(
        !tool_snap.ok,
        "tool-call probe must use Ollama: {tool_snap:?}"
    );
}
