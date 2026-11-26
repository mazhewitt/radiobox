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

// A single transient blip against the remote Ollama host (observed live:
// connection reset/timeout on an otherwise-healthy host, see incident
// 2026-07-11) used to fall straight through to fallback_no_opinion, which
// blindly plays candidates[0] — often the wrong programme. One retry absorbs
// that class of blip without adding meaningful latency to the rarer case of a
// genuinely down host (which still fails after the retry).
const RANK_MAX_ATTEMPTS: u32 = 2;
const RANK_RETRY_DELAY_MS: u64 = 250;

const SYSTEM_PROMPT: &str =
    "You are a BBC audio assistant. Given a user query and a numbered list of BBC programme titles, \
     pick the title that genuinely matches what the user asked for. The list may contain NO good \
     match — in that case you MUST return null. Do not pick the closest or least-bad option when \
     none of the titles actually matches the request; a wrong programme is worse than none. \
     Return ONLY a JSON object with two fields: \
     `index` (the 0-based integer of the genuinely-matching title, or null if none genuinely match) and \
     `reason` (one short sentence). Do not add any other text.";

#[derive(Debug, Deserialize)]
struct RankResponse {
    index: Option<usize>,
    reason: Option<String>,
}

/// Outcome of a ranking call. Transport failures are the `Err` arm of the Result;
/// the variants distinguish the model's three response shapes so the caller can log
/// them separately and propagate the model's `reason`.
#[derive(Debug, Clone, PartialEq)]
pub enum RankResult {
    /// The model chose candidate `index` (validated in range), with its stated reason.
    Picked {
        index: usize,
        reason: Option<String>,
        /// The ranker's probability for the pick: Kev's top probability, `None`
        /// from Gemma (which reports none).
        confidence: Option<f32>,
    },
    /// The model returned an explicit `null` (Gemma) or `none` (Kev) — no
    /// candidate genuinely matches. `confidence` as for `Picked`.
    NoMatch { confidence: Option<f32> },
    /// The response was malformed JSON or the chosen index was out of range.
    Invalid,
}

/// Extract the JSON-object span from model output before parsing.
///
/// `gemma4:e4b-nvfp4` ignores the `response_format: json_object` hint and wraps
/// its reply in a ```` ```json … ``` ```` markdown fence (and may add stray
/// prose), so a raw `serde_json::from_str` over the whole content fails and a
/// correct pick is misclassified as `Invalid`. Narrowing to the outermost
/// `{ … }` span strips the fence and any surrounding text. When no braces are
/// present the trimmed content is returned unchanged, so genuinely malformed
/// (non-JSON) replies still fail to parse and are classified `Invalid`.
fn extract_json_object(content: &str) -> &str {
    match (content.find('{'), content.rfind('}')) {
        (Some(start), Some(end)) if end >= start => &content[start..=end],
        _ => content.trim(),
    }
}

/// Ask Ollama to pick the best candidate title for `query`.
///
/// Returns `Ok(RankResult::Picked { .. })` when the model chooses a valid in-range
/// candidate, `Ok(RankResult::NoMatch)` when it returns `null`, `Ok(RankResult::Invalid)`
/// for a malformed or out-of-range response, and `Err` only after every transport
/// attempt (see `RANK_MAX_ATTEMPTS`) fails.
pub async fn rank_candidates(
    query: &str,
    candidate_titles: &[&str],
    cfg: &VoiceConfig,
) -> Result<RankResult> {
    if candidate_titles.is_empty() {
        return Ok(RankResult::NoMatch { confidence: None });
    }

    let mut last_err = None;
    for attempt in 1..=RANK_MAX_ATTEMPTS {
        match rank_candidates_once(query, candidate_titles, cfg).await {
            Ok(result) => return Ok(result),
            Err(err) => {
                last_err = Some(err);
                if attempt < RANK_MAX_ATTEMPTS {
                    tokio::time::sleep(Duration::from_millis(RANK_RETRY_DELAY_MS)).await;
                }
            }
        }
    }
    Err(last_err.expect("loop runs at least once, so an Err was recorded on every failing path"))
}

async fn rank_candidates_once(
    query: &str,
    candidate_titles: &[&str],
    cfg: &VoiceConfig,
) -> Result<RankResult> {
    // Native /api/chat rather than the OpenAI-compat endpoint: the compat
    // endpoint has no way to disable thinking, and gemma4:e4b-nvfp4 spends
    // ~10s monologuing in `reasoning` on this prompt shape — past
    // RANK_TIMEOUT_SECS on every call (prod outage, 2026-06/07). `think: false`
    // makes it answer immediately. Raising the timeout instead is wrong: the
    // thinking budget is unbounded and 10s is a bad voice-UX tax per turn.
    let url = format!("{}/api/chat", cfg.ollama_base_url.trim_end_matches('/'));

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
        "think": false,
        "stream": false,
        "format": "json",
        "keep_alive": cfg.keep_alive,
        "options": {"temperature": 0.0}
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
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("");

    let parsed: RankResponse = match serde_json::from_str(extract_json_object(content)) {
        Ok(r) => r,
        Err(_) => return Ok(RankResult::Invalid),
    };

    // Validate the index: in-range → Picked; explicit null → NoMatch; out of range → Invalid.
    match parsed.index {
        Some(i) if i < candidate_titles.len() => Ok(RankResult::Picked {
            index: i,
            reason: parsed.reason,
            confidence: None,
        }),
        Some(_) => Ok(RankResult::Invalid),
        None => Ok(RankResult::NoMatch { confidence: None }),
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
                    "/api/chat",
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

    /// A stub that records the request body it receives so tests can assert on
    /// the wire shape (endpoint, `think`, `stream`).
    async fn spawn_capturing_stub(
        body: serde_json::Value,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Option<Value>>>) {
        use axum::Json;
        use axum::{routing::post, Router};
        use std::sync::{Arc, Mutex};

        let captured: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
        let captured_in = captured.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new().route(
                    "/api/chat",
                    post(move |Json(req): Json<Value>| {
                        let b = body.clone();
                        let captured = captured_in.clone();
                        async move {
                            *captured.lock().unwrap() = Some(req);
                            Json(b)
                        }
                    }),
                ),
            )
            .await
            .ok();
        });
        (format!("http://{addr}"), captured)
    }

    #[tokio::test]
    async fn request_disables_thinking_and_streaming() {
        // gemma4:e4b-nvfp4 emits ~1,900 chars of thinking-mode reasoning
        // (~10s) on the ranker prompt, overrunning RANK_TIMEOUT_SECS on every
        // call — the ranker was 100% dead in prod for a month (see
        // .scratch/search-improvements/01). The native /api/chat
        // endpoint with `think: false` is the fix; `stream: false` because
        // /api/chat streams by default.
        let response = json!({
            "message": {"role": "assistant", "content": "{\"index\": 0, \"reason\": \"ok\"}"},
            "done": true
        });
        let (base, captured) = spawn_capturing_stub(response).await;
        let titles = ["PM"];
        let result = rank_candidates("pm", &titles, &cfg(&base)).await.unwrap();
        assert_eq!(
            result,
            RankResult::Picked {
                index: 0,
                reason: Some("ok".to_string()),
                confidence: None
            }
        );
        let req = captured
            .lock()
            .unwrap()
            .clone()
            .expect("stub saw a request");
        assert_eq!(req.get("think"), Some(&json!(false)));
        assert_eq!(req.get("stream"), Some(&json!(false)));
    }

    #[tokio::test]
    async fn returns_valid_index_from_model() {
        let response = json!({
            "message": {"role": "assistant", "content": "{\"index\": 1, \"reason\": \"Best match\"}"},
            "done": true
        });
        let base = spawn_stub(response).await;
        let titles = ["PM", "The Archers", "Today"];
        let result = rank_candidates("the archers", &titles, &cfg(&base))
            .await
            .unwrap();
        assert_eq!(
            result,
            RankResult::Picked {
                index: 1,
                reason: Some("Best match".to_string()),
                confidence: None
            }
        );
    }

    #[tokio::test]
    async fn null_index_is_no_match() {
        let response = json!({
            "message": {"role": "assistant", "content": "{\"index\": null, \"reason\": \"No match\"}"},
            "done": true
        });
        let base = spawn_stub(response).await;
        let titles = ["PM", "Today"];
        let result = rank_candidates("definitely not a show", &titles, &cfg(&base))
            .await
            .unwrap();
        assert_eq!(result, RankResult::NoMatch { confidence: None });
    }

    #[tokio::test]
    async fn malformed_json_is_invalid() {
        let response = json!({
            "message": {"role": "assistant", "content": "not json at all"},
            "done": true
        });
        let base = spawn_stub(response).await;
        let titles = ["PM"];
        let result = rank_candidates("pm", &titles, &cfg(&base)).await.unwrap();
        assert_eq!(result, RankResult::Invalid);
    }

    #[tokio::test]
    async fn out_of_range_index_is_invalid() {
        let response = json!({
            "message": {"role": "assistant", "content": "{\"index\": 99, \"reason\": \"oops\"}"},
            "done": true
        });
        let base = spawn_stub(response).await;
        let titles = ["PM", "Today"];
        let result = rank_candidates("pm", &titles, &cfg(&base)).await.unwrap();
        assert_eq!(result, RankResult::Invalid);
    }

    #[tokio::test]
    async fn markdown_fenced_json_is_parsed_not_invalid() {
        // gemma4:e4b-nvfp4 ignores response_format=json_object and wraps its
        // reply in a ```json … ``` markdown fence. The ranker must strip the
        // fence before parsing; otherwise a correct pick is misclassified as
        // Invalid and the on-demand resolution is wrongly refused as
        // unknown_entity. Live repro: "play desert island discs" returned
        // index 0 fenced → llm_invalid → play-stop-fixture-e2e failure.
        let response = json!({
            "message": {"role": "assistant", "content":
                "```json\n{\n  \"index\": 0,\n  \"reason\": \"Exact match.\"\n}\n```"},
            "done": true
        });
        let base = spawn_stub(response).await;
        let titles = ["Desert Island Discs", "Your Desert Island Discs"];
        let result = rank_candidates("desert island discs", &titles, &cfg(&base))
            .await
            .unwrap();
        assert_eq!(
            result,
            RankResult::Picked {
                index: 0,
                reason: Some("Exact match.".to_string()),
                confidence: None
            }
        );
    }

    #[tokio::test]
    async fn returns_err_on_transport_error() {
        // Port that should be refused (we pick a random ephemeral range that nothing listens on)
        let base = "http://127.0.0.1:1"; // port 1 is privileged and always refused
        let titles = ["PM"];
        let result = rank_candidates("pm", &titles, &cfg(base)).await;
        assert!(result.is_err());
    }

    /// A stub that fails its first N requests (connection accepted, then the
    /// handler closes without responding — mimics the transient timeout/reset
    /// seen against the remote Ollama host) before succeeding.
    async fn spawn_flaky_stub(fail_count: usize, body: serde_json::Value) -> String {
        use axum::response::IntoResponse;
        use axum::Json;
        use axum::{routing::post, Router};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let calls = Arc::new(AtomicUsize::new(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new().route(
                    "/api/chat",
                    post(move || {
                        let b = body.clone();
                        let calls = calls.clone();
                        async move {
                            let n = calls.fetch_add(1, Ordering::SeqCst);
                            if n < fail_count {
                                // Return a 503 rather than dropping the connection —
                                // reqwest surfaces a dropped connection identically,
                                // and this is deterministic across platforms.
                                axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response()
                            } else {
                                Json(b).into_response()
                            }
                        }
                    }),
                ),
            )
            .await
            .ok();
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn retries_after_a_single_transient_failure_then_succeeds() {
        let response = json!({
            "message": {"role": "assistant", "content": "{\"index\": 0, \"reason\": \"Exact match\"}"},
            "done": true
        });
        let base = spawn_flaky_stub(1, response).await;
        let titles = ["Today"];
        let result = rank_candidates("the today programme", &titles, &cfg(&base))
            .await
            .unwrap();
        assert_eq!(
            result,
            RankResult::Picked {
                index: 0,
                reason: Some("Exact match".to_string()),
                confidence: None
            }
        );
    }

    #[tokio::test]
    async fn gives_up_as_err_after_exhausting_retries() {
        let response = json!({
            "message": {"role": "assistant", "content": "{\"index\": 0, \"reason\": \"unused\"}"},
            "done": true
        });
        // Fails more times than the retry budget allows.
        let base = spawn_flaky_stub(RANK_MAX_ATTEMPTS as usize + 5, response).await;
        let titles = ["PM"];
        let result = rank_candidates("pm", &titles, &cfg(&base)).await;
        assert!(result.is_err());
    }
}
