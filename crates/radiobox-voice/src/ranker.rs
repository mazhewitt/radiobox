//! Thin Ollama call for candidate ranking.
//!
//! Sends `(query, [candidate_titles])` to Ollama and returns the chosen index
//! (or `None` if the model has no confident pick). Reuses `OLLAMA_BASE_URL`
//! and the `gemma4:e4b` model via `VoiceConfig`.
//!
//! Malformed or out-of-range responses are treated as `Ok(None)` — the caller
//! must fall back to deterministic scoring in that case.

use crate::types::VoiceConfig;
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

// 2s was too aggressive on dev VMs: cold-starting gemma4:e4b on laptop CPU
// takes ~5–6s before any tokens stream, even though warm calls are sub-second
// thanks to `keep_alive: 24h`. The deterministic fallback is reliable, so this
// budget is mostly about absorbing the first cold-start hit per process lifetime.
const RANK_TIMEOUT_SECS: u64 = 8;

const SYSTEM_PROMPT: &str =
    "You are a BBC audio assistant. Given a user query and a numbered list of BBC programme titles, \
     pick the best match. Return ONLY a JSON object with two fields: \
     `index` (the 0-based integer of the best match, or null if none fit) and \
     `reason` (one short sentence). Do not add any other text.";

#[derive(Debug, Deserialize)]
struct RankResponse {
    index: Option<usize>,
    #[allow(dead_code)]
    reason: Option<String>,
}

/// Ask Ollama to pick the best candidate title for `query`.
///
/// Returns `Ok(Some(i))` if the model chooses candidate `i`,
/// `Ok(None)` if it returns `null` or a malformed/out-of-range response,
/// and `Err` only on transport failures.
pub async fn rank_candidates(
    query: &str,
    candidate_titles: &[&str],
    cfg: &VoiceConfig,
) -> Result<Option<usize>> {
    if candidate_titles.is_empty() {
        return Ok(None);
    }

    let url = format!(
        "{}/v1/chat/completions",
        cfg.ollama_base_url.trim_end_matches('/')
    );

    let numbered: Vec<String> = candidate_titles
        .iter()
        .enumerate()
        .map(|(i, t)| format!("{i}: {t}"))
        .collect();
    let user_msg = format!("Query: {query}\nCandidates:\n{}", numbered.join("\n"));

    let body = json!({
        "model": cfg.model,
        "messages": [
            {"role": "system", "content": SYSTEM_PROMPT},
            {"role": "user", "content": user_msg}
        ],
        "response_format": {"type": "json_object"},
        "keep_alive": cfg.keep_alive,
        "temperature": 0.0
    });

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(RANK_TIMEOUT_SECS))
        .build()?;

    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .with_context(|| format!("POST {url}"))?;

    let status = resp.status();
    let raw: Value = resp
        .json()
        .await
        .with_context(|| format!("decoding JSON response (status {status})"))?;

    if !status.is_success() {
        anyhow::bail!("Ollama ranker returned {status}: {raw}");
    }

    let content = raw
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("");

    let parsed: RankResponse = match serde_json::from_str(content) {
        Ok(r) => r,
        Err(_) => return Ok(None),
    };

    // Validate the index is in-range
    match parsed.index {
        Some(i) if i < candidate_titles.len() => Ok(Some(i)),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(base_url: &str) -> VoiceConfig {
        VoiceConfig {
            ollama_base_url: base_url.to_string(),
            model: "gemma4:e4b".to_string(),
            keep_alive: "1m".to_string(),
            request_timeout_secs: 10,
        }
    }

    // Tests use a real TCP listener to simulate Ollama responses.

    async fn spawn_stub(body: serde_json::Value) -> String {
        use axum::Json;
        use axum::{routing::post, Router};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new().route(
                    "/v1/chat/completions",
                    post(move || {
                        let b = body.clone();
                        async move { Json(b) }
                    }),
                ),
            )
            .await
            .ok();
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn returns_valid_index_from_model() {
        let response = json!({
            "choices": [{"message": {"content": "{\"index\": 1, \"reason\": \"Best match\"}"}}]
        });
        let base = spawn_stub(response).await;
        let titles = ["PM", "The Archers", "Today"];
        let result = rank_candidates("the archers", &titles, &cfg(&base))
            .await
            .unwrap();
        assert_eq!(result, Some(1));
    }

    #[tokio::test]
    async fn returns_none_for_null_index() {
        let response = json!({
            "choices": [{"message": {"content": "{\"index\": null, \"reason\": \"No match\"}"}}]
        });
        let base = spawn_stub(response).await;
        let titles = ["PM", "Today"];
        let result = rank_candidates("definitely not a show", &titles, &cfg(&base))
            .await
            .unwrap();
        assert_eq!(result, None);
    }

    #[tokio::test]
    async fn returns_none_for_malformed_json() {
        let response = json!({
            "choices": [{"message": {"content": "not json at all"}}]
        });
        let base = spawn_stub(response).await;
        let titles = ["PM"];
        let result = rank_candidates("pm", &titles, &cfg(&base)).await.unwrap();
        assert_eq!(result, None);
    }

    #[tokio::test]
    async fn returns_none_for_out_of_range_index() {
        let response = json!({
            "choices": [{"message": {"content": "{\"index\": 99, \"reason\": \"oops\"}"}}]
        });
        let base = spawn_stub(response).await;
        let titles = ["PM", "Today"];
        let result = rank_candidates("pm", &titles, &cfg(&base)).await.unwrap();
        assert_eq!(result, None);
    }

    #[tokio::test]
    async fn returns_err_on_transport_error() {
        // Port that should be refused (we pick a random ephemeral range that nothing listens on)
        let base = "http://127.0.0.1:1"; // port 1 is privileged and always refused
        let titles = ["PM"];
        let result = rank_candidates("pm", &titles, &cfg(base)).await;
        assert!(result.is_err());
    }
}
