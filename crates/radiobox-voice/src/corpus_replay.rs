//! Corpus replay of the aggregator intent path: the committed baseline
//! fixture, the drift comparison, and the nightly Loki push line.
//!
//! Shared by the `make test-all` leg (`tests/corpus_replay.rs`) and the
//! nightly `corpus-replay` binary on the Studio (`src/bin/corpus_replay.rs`,
//! .scratch/corpus-replay-per-quant-ci-gating unit 2). The binary embeds the
//! fixture through [`FIXTURE_JSON`] so it never reads the dev checkout.

use crate::results::Stamp;
use crate::{ollama, Input, VoiceConfig};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// The committed baseline, embedded at compile time.
pub const FIXTURE_JSON: &str = include_str!("../tests/fixtures/corpus_replay_nvfp4.json");

/// Loki stream label of the nightly line (`{job="corpus-replay"}`); the
/// Grafana rule `corpus-replay-drift.yml` selects on it.
pub const LOKI_JOB: &str = "corpus-replay";

/// Fixture row, preserving the spike's columns. Runs compare against
/// `expected_tool` (= `thinkT_tool`).
#[derive(Debug, Deserialize, Serialize)]
pub struct CorpusRow {
    pub utt: String,
    pub hist: Option<String>,
    pub src: String,
    pub v1_tool: String,
    pub v1_ms: f64,
    #[serde(rename = "thinkF_tool")]
    pub think_false_tool: String,
    #[serde(rename = "thinkF_ms")]
    pub think_false_ms: f64,
    #[serde(rename = "thinkT_tool")]
    pub expected_tool: String,
    #[serde(rename = "thinkT_ms")]
    pub think_true_ms: f64,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Meta {
    #[serde(flatten)]
    pub stamp: Stamp,
    pub captured_at: String,
    pub git_rev: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Fixture {
    pub meta: Meta,
    pub rows: Vec<CorpusRow>,
}

/// The embedded baseline.
pub fn embedded_fixture() -> Fixture {
    serde_json::from_str(FIXTURE_JSON).expect("embedded corpus fixture parses")
}

/// `(utterance, expected, observed)`.
pub type Drift = (String, String, String);

/// Pure verdict for a `test-all` replay run: `None` = green. A stamp
/// mismatch is red even with zero drifted rows; otherwise any drifted row
/// is red.
pub fn failure_message(
    baseline: &Stamp,
    live: &Stamp,
    drifted: &[Drift],
    total: usize,
) -> Option<String> {
    let detail = drifted
        .iter()
        .map(|(u, exp, got)| format!("  {u:?}\n    expected: {exp}\n    got:      {got}"))
        .collect::<Vec<_>>()
        .join("\n");
    if baseline != live {
        let fmt = |s: &Stamp| {
            format!(
                "ollama {} {}@{}",
                s.ollama_version,
                s.model,
                short(&s.digest)
            )
        };
        return Some(format!(
            "ENVIRONMENT CHANGED: {} \u{2192} {}; if the drift is acceptable re-capture with \
             RADIOBOX_CAPTURE_CORPUS_BASELINE=1 and commit the new stamp{RECAPTURE_REDEPLOY}\n\
             {}/{total} rows drifted:\n{detail}",
            fmt(baseline),
            fmt(live),
            drifted.len()
        ));
    }
    if drifted.is_empty() {
        return None;
    }
    Some(format!(
        "ROUTING DRIFT: your change moved {} rows (of {total}); if the drift is acceptable \
         re-capture with RADIOBOX_CAPTURE_CORPUS_BASELINE=1 and commit{RECAPTURE_REDEPLOY}:\n{detail}",
        drifted.len()
    ))
}

/// The nightly Studio binary embeds the fixture at build time, so a
/// committed re-capture keeps alerting as drift until it is rebuilt.
const RECAPTURE_REDEPLOY: &str = ", then run `make deploy-macstudio` from a clean workspace \
     so the nightly corpus-replay binary embeds the new baseline";

/// 12-character digest short form.
pub fn short(digest: &str) -> &str {
    &digest[..digest.len().min(12)]
}

/// One aggregator-path routing: the tool name, or `(no tool call)`.
/// Replayed under the SAME `think` regime prod uses
/// (`ollama::AGGREGATOR_THINK`).
pub async fn route(
    utt: &str,
    cfg: &VoiceConfig,
    system_prompt: &str,
    tools: &[serde_json::Value],
) -> Result<String, String> {
    let input = Input::text(utt.to_string());
    match ollama::chat(&input, cfg, system_prompt, tools, ollama::AGGREGATOR_THINK).await {
        Ok(tc) => Ok(tc.name),
        Err(err) => {
            let s = err.to_string();
            // The fixture's sentinel for utterances that route to no tool.
            if s.contains("did not pick any tool") || s.contains("NoToolCall") {
                Ok("(no tool call)".to_string())
            } else {
                Err(s)
            }
        }
    }
}

/// The nightly Loki line. Only `drifted > 0` alerts; `env_changed` is
/// visible in Grafana but never an alert condition (decision 2026-11-14).
pub fn push_line(drifted: usize, env_changed: bool, live: &Stamp) -> String {
    format!(
        "drifted={} env_changed={} ollama={} digest={}",
        drifted,
        env_changed,
        live.ollama_version,
        short(&live.digest)
    )
}

/// Loki `/loki/api/v1/push` body, same shape as
/// `tools/turn_audit/src/loki_client.py::push_line`.
pub fn loki_push_body(line: &str, ts_ns: u128) -> serde_json::Value {
    serde_json::json!({
        "streams": [{
            "stream": { "job": LOKI_JOB },
            "values": [[ts_ns.to_string(), line]],
        }]
    })
}

/// POST one line to Loki with a bounded timeout.
pub async fn push_to_loki(
    loki_url: &str,
    line: &str,
    ts_ns: u128,
    timeout: Duration,
) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| e.to_string())?;
    client
        .post(format!(
            "{}/loki/api/v1/push",
            loki_url.trim_end_matches('/')
        ))
        .json(&loki_push_body(line, ts_ns))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map(|_| ())
        .map_err(|e| format!("loki push: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(v: &str, d: &str) -> Stamp {
        Stamp {
            ollama_version: v.into(),
            model: "gemma4:e4b-nvfp4".into(),
            digest: d.into(),
        }
    }
    const DIGEST: &str = "64af8205368d06c46ab8e2fdc458ad9465caaf7d020544fdfab0ea7f30602a66";

    #[test]
    fn push_line_clean_run() {
        assert_eq!(
            push_line(0, false, &stamp("0.40.15", DIGEST)),
            "drifted=0 env_changed=false ollama=0.40.15 digest=64af8205368d"
        );
    }

    #[test]
    fn push_line_env_changed_without_drift() {
        assert_eq!(
            push_line(0, true, &stamp("0.41.0", DIGEST)),
            "drifted=0 env_changed=true ollama=0.41.0 digest=64af8205368d"
        );
    }

    #[test]
    fn push_line_drifted_rows() {
        assert_eq!(
            push_line(2, false, &stamp("0.40.15", DIGEST)),
            "drifted=2 env_changed=false ollama=0.40.15 digest=64af8205368d"
        );
    }

    #[test]
    fn push_line_short_digest_is_twelve_chars_and_tolerates_short_input() {
        assert!(push_line(0, false, &stamp("v", "abc")).ends_with(" digest=abc"));
        assert_eq!(short(DIGEST).len(), 12);
    }

    #[test]
    fn loki_body_has_job_label_and_ns_timestamp() {
        let body = loki_push_body("drifted=0", 1_794_490_000_000_000_000);
        assert_eq!(
            body,
            serde_json::json!({"streams": [{
                "stream": {"job": "corpus-replay"},
                "values": [["1794490000000000000", "drifted=0"]],
            }]})
        );
    }

    #[test]
    fn embedded_fixture_is_stamped() {
        let f = embedded_fixture();
        assert!(!f.rows.is_empty());
        assert!(!f.meta.stamp.digest.is_empty());
    }

    #[tokio::test]
    async fn push_to_loki_posts_the_body() {
        use std::sync::{Arc, Mutex};
        let got: Arc<Mutex<Option<serde_json::Value>>> = Arc::default();
        let g = got.clone();
        let app = axum::Router::new().route(
            "/loki/api/v1/push",
            axum::routing::post(move |axum::Json(v): axum::Json<serde_json::Value>| {
                let g = g.clone();
                async move {
                    *g.lock().unwrap() = Some(v);
                    axum::http::StatusCode::NO_CONTENT
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        push_to_loki(&format!("http://{addr}/"), "drifted=1", 7, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(got.lock().unwrap().take(), Some(loki_push_body("drifted=1", 7)));
    }

    #[tokio::test]
    async fn push_to_loki_reports_an_http_error() {
        let app = axum::Router::new().route(
            "/loki/api/v1/push",
            axum::routing::post(|| async { axum::http::StatusCode::BAD_REQUEST }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        assert!(push_to_loki(&format!("http://{addr}"), "x", 1, Duration::from_secs(5))
            .await
            .is_err());
    }
}
