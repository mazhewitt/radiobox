//! The Kev ranker probe writes the log lines the `ranker-probe-degraded` alert
//! matches (`deploy/nas/loki-grafana/grafana/provisioning/alerting/
//! ranker-probe-degraded.yml`: `ranker liveness probe ok` and `ranker liveness
//! probe DEGRADED`), openspec change `kev-ranker` task 6.2.
//!
//! Own test binary because the tests install a log-capturing subscriber.

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_orchestrator::ranker_backend::{KevSettings, RankerBackend};
use radiobox_orchestrator::ranker_bands::RankerBands;
use radiobox_orchestrator::ranker_probe::{
    run_ranker_probe_for, RankerProbeState, ToolCallProbeState,
};
use radiobox_voice::VoiceConfig;
use serde_json::{json, Value};

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Captured;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn fixture_response(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../radiobox-voice/tests/fixtures/kev-ranker")
        .join(format!("{name}.json"));
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    let row: Value = serde_json::from_str(&raw).expect("fixture JSON");
    row["response"].clone()
}

/// Kev stub: `/v1/models` at the served temperature, `/v1/systemone` with
/// the given fixture row's recorded reply.
async fn spawn_kev(row: &str) -> String {
    let reply = fixture_response(row);
    let models = json!({ "models": [
        { "name": "kev-latest", "temperature": 2.406050072164233, "run": "runs/kev-4b",
          "base": "Qwen/Qwen3.5-4B-Base", "backend": "mlx", "dtype": "bfloat16" },
        { "name": "jev-latest", "temperature": 2.406050072164233, "run": "runs/kev-4b",
          "base": "Qwen/Qwen3.5-4B-Base", "backend": "mlx", "dtype": "bfloat16" }
    ]});
    let app = Router::new()
        .route(
            "/v1/models",
            get(move || {
                let m = models.clone();
                async move { Json(m) }
            }),
        )
        .route(
            "/v1/systemone",
            post(move || {
                let r = reply.clone();
                async move { Json(r) }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    format!("http://{addr}")
}

/// One probe tick on the Kev backend; returns the captured log text.
async fn one_tick(row: &str) -> String {
    let captured = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(captured.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let url = spawn_kev(row).await;
    let backend = RankerBackend::Kev(KevSettings {
        url,
        timeout: Duration::from_millis(1000),
        bands: RankerBands::default(),
        temperature: 2.41,
    });
    let dead_ollama = VoiceConfig {
        ollama_base_url: "http://127.0.0.1:1".to_string(),
        model: "gemma4:e4b".to_string(),
        keep_alive: "1m".to_string(),
        request_timeout_secs: 2,
    };
    let ranker = Arc::new(RankerProbeState::default());
    let tool_call = Arc::new(ToolCallProbeState::default());
    // `#[tokio::test]` is current-thread, so the spawned loop logs here.
    let handle = tokio::spawn(run_ranker_probe_for(
        backend,
        dead_ollama,
        ranker.clone(),
        tool_call.clone(),
        Duration::from_millis(10),
        Duration::from_secs(3600),
    ));
    for _ in 0..200 {
        if tool_call.snapshot().await.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    handle.abort();
    assert!(ranker.snapshot().await.is_some(), "the ranker probe ran");
    let bytes = captured.0.lock().unwrap().clone();
    String::from_utf8(bytes).unwrap()
}

#[tokio::test]
async fn a_healthy_kev_probe_logs_the_ok_line_the_alert_counts() {
    // "the archers": Kev chose "The Archers", a probe candidate.
    let logs = one_tick("case11-order0").await;
    assert!(logs.contains("ranker liveness probe ok"), "logs:\n{logs}");
    assert!(
        !logs.contains("ranker liveness probe DEGRADED"),
        "logs:\n{logs}"
    );
}

#[tokio::test]
async fn a_kev_none_logs_the_degraded_line_the_alert_counts() {
    // "nioni.": Kev chose `none`.
    let logs = one_tick("case09-order0").await;
    let line = logs
        .lines()
        .find(|l| l.contains("ranker liveness probe DEGRADED"))
        .unwrap_or_else(|| panic!("no degraded line; logs:\n{logs}"));
    assert!(line.contains("no match"), "line: {line}");
    assert!(!logs.contains("ranker liveness probe ok"), "logs:\n{logs}");
}
