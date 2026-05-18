//! Ollama native `/api/chat` client.
//!
//! Targets Ollama's native chat endpoint (not the OpenAI-compat
//! `/v1/chat/completions`) so that:
//!
//! - The body `keep_alive` field is honoured (the OpenAI-compat shim
//!   silently drops it and falls back to the server default 5-minute
//!   TTL), eliminating the orchestrator-side ping loop.
//! - Each call site can pass `think: bool` to gate Gemma 4's
//!   chain-of-thought. The aggregator path passes `think: true` (full
//!   12-tool routing needs reasoning); scoped per-skill calls pass
//!   `think: false` (1–3 tool entity extraction is fine without it,
//!   and runs ~7× faster on `gemma4:e4b-nvfp4`). See
//!   `openspec/changes/tighten-voice-turn-latency-budget/design.md` D2.

use crate::tools::ToolCall;
use crate::types::{Input, VoiceConfig, VoiceError};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::time::Duration;

fn map_ollama_send_error(base_url: &str, error: reqwest::Error) -> anyhow::Error {
    if error.is_connect() || error.is_timeout() {
        return VoiceError::OllamaUnreachable {
            base_url: base_url.to_string(),
            source: error,
        }
        .into();
    }

    error.into()
}

/// Send one chat request and return the parsed tool call.
///
/// `think` gates Gemma 4's chain-of-thought. Pass `true` from the
/// aggregator (12-tool routing — disambiguation needs reasoning) and
/// `false` from scoped per-skill call sites (1–3 tools — entity
/// extraction is faster and routes correctly without thinking).
pub async fn chat(
    input: &Input,
    cfg: &VoiceConfig,
    system_prompt: &str,
    tools: &[Value],
    think: bool,
) -> Result<ToolCall> {
    let url = format!(
        "{}/api/chat",
        cfg.ollama_base_url.trim_end_matches('/')
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(cfg.request_timeout_secs))
        .build()?;

    let t = input
        .text
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("voice intent input is empty: no text"))?;
    let user_content = Value::String(t.to_string());

    let body = json!({
        "model": cfg.model,
        "messages": [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": user_content}
        ],
        "tools": tools,
        "stream": false,
        "think": think,
        "keep_alive": cfg.keep_alive,
        "options": {
            "temperature": 0.0
        }
    });

    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|error| map_ollama_send_error(&cfg.ollama_base_url, error))
        .with_context(|| format!("POST {url}"))?;

    let status = resp.status();
    let body: Value = resp
        .json()
        .await
        .with_context(|| format!("decoding JSON response (status {status})"))?;

    if !status.is_success() {
        anyhow::bail!("ollama returned {status}: {body}");
    }

    parse_tool_call(&body)
}

/// Send a plain text chat (no tools, no audio) and return the model's reply.
///
/// Used by skills that want Gemma to compose free-form prose from structured
/// input — e.g. weather summarisation. Distinct from [`chat`] because that
/// function is hard-coded to send tool definitions and parse a tool call
/// back; threading a "no tools" branch through it complicates the
/// latency-sensitive intent path.
///
/// Always passes `think: false` — Gemma 4's reasoning is unwanted for
/// short-form prose and burns the entire `num_predict` budget if left on.
pub async fn chat_text(
    system: &str,
    user: &str,
    cfg: &VoiceConfig,
) -> Result<String> {
    let url = format!(
        "{}/api/chat",
        cfg.ollama_base_url.trim_end_matches('/')
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(cfg.request_timeout_secs))
        .build()?;

    let body = json!({
        "model": cfg.model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user}
        ],
        "stream": false,
        "think": false,
        "options": {
            "num_predict": 120,
            "temperature": 0.2
        },
        "keep_alive": cfg.keep_alive
    });

    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|error| map_ollama_send_error(&cfg.ollama_base_url, error))
        .with_context(|| format!("POST {url}"))?;

    let status = resp.status();
    let body: Value = resp
        .json()
        .await
        .with_context(|| format!("decoding JSON response (status {status})"))?;

    if !status.is_success() {
        anyhow::bail!("ollama returned {status}: {body}");
    }

    let content = body
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("response has no message.content: {body}"))?
        .trim()
        .to_string();

    if content.is_empty() {
        anyhow::bail!("ollama returned empty content");
    }
    Ok(content)
}

/// Short, single-token text chat for the skill-picker router. The caller
/// builds a system prompt enumerating skill ids and one-line descriptions;
/// the user message is the utterance. The model is expected to return a
/// single skill id with no prose. `temperature=0` for determinism;
/// `num_predict` capped low because the response is one token of meaning.
/// Reuses the same `/api/chat` surface as `chat_text` — no new endpoint,
/// no second resident model (per the skill-routing capability).
pub async fn pick_skill(
    system: &str,
    user: &str,
    cfg: &VoiceConfig,
) -> Result<String> {
    let url = format!(
        "{}/api/chat",
        cfg.ollama_base_url.trim_end_matches('/')
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(cfg.request_timeout_secs))
        .build()?;

    let body = json!({
        "model": cfg.model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user}
        ],
        "stream": false,
        "think": false,
        "options": {
            "num_predict": 16,
            "temperature": 0.0
        },
        "keep_alive": cfg.keep_alive
    });

    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|error| map_ollama_send_error(&cfg.ollama_base_url, error))
        .with_context(|| format!("POST {url}"))?;

    let status = resp.status();
    let body: Value = resp
        .json()
        .await
        .with_context(|| format!("decoding JSON response (status {status})"))?;

    if !status.is_success() {
        anyhow::bail!("ollama returned {status}: {body}");
    }

    let content = body
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("response has no message.content: {body}"))?
        .trim()
        .to_string();

    Ok(content)
}

/// Prime Ollama to keep the configured model resident.
///
/// Issues a trivial single-token chat to `/api/chat` with `keep_alive`
/// set from config; Ollama honours the per-request `keep_alive` on the
/// native endpoint, so this single call replaces the pre-change
/// orchestrator-side 3-minute ping loop. Called once at orchestrator
/// startup; with `keep_alive: "24h"` the model stays loaded for the
/// life of a household session.
pub async fn warmup(cfg: &VoiceConfig) -> Result<()> {
    let url = format!(
        "{}/api/chat",
        cfg.ollama_base_url.trim_end_matches('/')
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(cfg.request_timeout_secs))
        .build()?;

    let body = json!({
        "model": cfg.model,
        "messages": [{"role": "user", "content": "ping"}],
        "stream": false,
        "think": false,
        "keep_alive": cfg.keep_alive,
        "options": {
            "num_predict": 1,
            "temperature": 0.0
        }
    });

    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|error| map_ollama_send_error(&cfg.ollama_base_url, error))
        .with_context(|| format!("POST {url}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        anyhow::bail!("warmup failed: {status}: {txt}");
    }
    Ok(())
}

fn parse_tool_call(body: &Value) -> Result<ToolCall> {
    let message = body
        .get("message")
        .ok_or_else(|| anyhow::anyhow!("response has no message: {body}"))?;

    let tool_calls = message.get("tool_calls").and_then(|v| v.as_array());

    let Some(calls) = tool_calls else {
        let prose = message
            .get("content")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        return Err(VoiceError::NoToolCall { reply: prose }.into());
    };

    let first = calls
        .first()
        .ok_or_else(|| anyhow::anyhow!("empty tool_calls array"))?;

    let function = first
        .get("function")
        .ok_or_else(|| anyhow::anyhow!("tool call missing function object: {first}"))?;

    let name = function
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("tool call missing function name: {function}"))?
        .to_string();

    // Native `/api/chat` returns arguments as a JSON object, but the
    // OpenAI-compat surface returned a JSON-encoded string. Handle both
    // — `arguments-as-string` is cheap to keep and lets us interoperate
    // with adapters or future Ollama API churn.
    let raw_args = function
        .get("arguments")
        .ok_or_else(|| anyhow::anyhow!("tool call missing arguments: {function}"))?;

    let arguments: Value = match raw_args {
        Value::String(s) => serde_json::from_str(s)
            .with_context(|| format!("arguments is not valid JSON: {s:?}"))?,
        other => other.clone(),
    };

    Ok(ToolCall { name, arguments })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_native_response_with_string_arguments() {
        // Native `/api/chat` response shape. Some Ollama versions/quants
        // still emit `arguments` as a JSON-encoded string (the legacy
        // OpenAI-style); we accept both.
        let body = json!({
            "message": {
                "role": "assistant",
                "tool_calls": [
                    {
                        "function": {
                            "name": "play_live_radio",
                            "arguments": "{\"station\":\"Radio 4\",\"heard_text\":\"play Radio 4\"}"
                        }
                    }
                ]
            },
            "done": true,
            "done_reason": "stop"
        });
        let tc = parse_tool_call(&body).unwrap();
        assert_eq!(tc.name, "play_live_radio");
        assert_eq!(
            tc.arguments.get("station").unwrap().as_str(),
            Some("Radio 4")
        );
    }

    #[test]
    fn parse_native_response_with_object_arguments() {
        // Native `/api/chat` typically returns `arguments` as a JSON
        // object (not a string). This is the path most prod traffic
        // takes on `gemma4:e4b-nvfp4`.
        let body = json!({
            "message": {
                "role": "assistant",
                "tool_calls": [
                    {
                        "function": {
                            "name": "now_playing",
                            "arguments": {"heard_text": "what's playing"}
                        }
                    }
                ]
            },
            "done": true,
            "done_reason": "stop"
        });
        let tc = parse_tool_call(&body).unwrap();
        assert_eq!(tc.name, "now_playing");
        assert_eq!(
            tc.arguments.get("heard_text").unwrap().as_str(),
            Some("what's playing")
        );
    }

    #[tokio::test]
    async fn chat_targets_native_api_with_think_and_keep_alive() {
        use axum::{routing::post, Json, Router};
        use std::sync::{Arc, Mutex};

        let captured: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
        let tracked = captured.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new().route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let tracked = tracked.clone();
                async move {
                    *tracked.lock().unwrap() = Some(body);
                    Json(json!({
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "function": {
                                    "name": "start_timer",
                                    "arguments": {"duration_secs": 12, "heard_text": "set a 12 second timer"}
                                }
                            }]
                        },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let cfg = VoiceConfig {
            ollama_base_url: format!("http://{}", addr),
            model: "gemma4:e4b".to_string(),
            keep_alive: "24h".to_string(),
            request_timeout_secs: 5,
        };
        let tc = chat(
            &Input::text("set a 12 second timer"),
            &cfg,
            "sys",
            &[],
            true,
        )
        .await
        .expect("chat ok");
        assert_eq!(tc.name, "start_timer");

        let body = captured.lock().unwrap().clone().expect("server got body");
        // Native body shape: think + keep_alive on the request body, no
        // tool_choice / reasoning_effort.
        assert_eq!(body["model"], json!("gemma4:e4b"));
        assert_eq!(body["think"], json!(true));
        assert_eq!(body["keep_alive"], json!("24h"));
        assert_eq!(body["stream"], json!(false));
        assert!(
            body.get("tool_choice").is_none(),
            "tool_choice should be dropped on the native endpoint"
        );
        assert!(
            body.get("reasoning_effort").is_none(),
            "reasoning_effort should be dropped on the native endpoint"
        );
        // User content is a plain JSON string (sanity check carried over
        // from the pre-change `_never_array` test).
        let content = &body["messages"][1]["content"];
        assert!(content.is_string(), "content must be a JSON string, got {content}");
        assert_eq!(content.as_str(), Some("set a 12 second timer"));
    }

    #[tokio::test]
    async fn chat_passes_think_false_through() {
        use axum::{routing::post, Json, Router};
        use std::sync::{Arc, Mutex};

        let captured: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
        let tracked = captured.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new().route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let tracked = tracked.clone();
                async move {
                    *tracked.lock().unwrap() = Some(body);
                    Json(json!({
                        "message": {
                            "role": "assistant",
                            "tool_calls": [{
                                "function": {
                                    "name": "now_playing",
                                    "arguments": {"heard_text": "what's playing"}
                                }
                            }]
                        }
                    }))
                }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let cfg = VoiceConfig {
            ollama_base_url: format!("http://{}", addr),
            model: "gemma4:e4b".to_string(),
            keep_alive: "24h".to_string(),
            request_timeout_secs: 5,
        };
        chat(&Input::text("what's playing"), &cfg, "sys", &[], false)
            .await
            .expect("chat ok");

        let body = captured.lock().unwrap().clone().expect("server got body");
        assert_eq!(body["think"], json!(false));
    }

    #[test]
    fn prose_reply_errors_as_no_tool_call() {
        let body = json!({
            "message": {
                "role": "assistant",
                "content": "I'm sorry, I can't help with that."
            },
            "done": true,
            "done_reason": "stop"
        });
        let err = parse_tool_call(&body).unwrap_err();
        assert!(err.to_string().contains("did not pick any tool"));
    }

    #[tokio::test]
    async fn chat_text_returns_content_and_targets_native_api() {
        use axum::{routing::post, Json, Router};
        use std::sync::{Arc, Mutex};

        let captured: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
        let tracked = captured.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new().route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let tracked = tracked.clone();
                async move {
                    *tracked.lock().unwrap() = Some(body);
                    Json(json!({
                        "message": {
                            "role": "assistant",
                            "content": "  It's sunny in Zürich, around 18 degrees.  "
                        },
                        "done": true,
                        "done_reason": "stop"
                    }))
                }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let cfg = VoiceConfig {
            ollama_base_url: format!("http://{}", addr),
            model: "gemma4:e4b".to_string(),
            keep_alive: "24h".to_string(),
            request_timeout_secs: 5,
        };
        let reply = chat_text("system msg", "user msg", &cfg).await.unwrap();
        assert_eq!(reply, "It's sunny in Zürich, around 18 degrees.");

        let body = captured.lock().unwrap().clone().expect("server got a body");
        assert_eq!(body["model"], json!("gemma4:e4b"));
        assert_eq!(body["keep_alive"], json!("24h"));
        assert_eq!(body["stream"], json!(false));
        // think: false is the load-bearing field — without it gemma4
        // burns the entire token budget on reasoning and returns empty
        // content. See chat_text doc comment.
        assert_eq!(body["think"], json!(false));
        assert_eq!(body["options"]["num_predict"], json!(120));
        assert_eq!(body["options"]["temperature"], json!(0.2));
        assert!(body.get("tools").is_none(), "chat_text must not send tools");
        assert!(
            body.get("tool_choice").is_none(),
            "chat_text must not send tool_choice"
        );
        assert_eq!(body["messages"][0]["role"], json!("system"));
        assert_eq!(body["messages"][0]["content"], json!("system msg"));
        assert_eq!(body["messages"][1]["role"], json!("user"));
        assert_eq!(body["messages"][1]["content"], json!("user msg"));
    }

    #[tokio::test]
    async fn chat_text_errors_on_empty_content() {
        use axum::{routing::post, Json, Router};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new().route(
            "/api/chat",
            post(|Json(_): Json<Value>| async {
                Json(json!({
                    "message": { "role": "assistant", "content": "" },
                    "done": true,
                    "done_reason": "stop"
                }))
            }),
        );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let cfg = VoiceConfig {
            ollama_base_url: format!("http://{}", addr),
            model: "gemma4:e4b".to_string(),
            keep_alive: "24h".to_string(),
            request_timeout_secs: 5,
        };
        let err = chat_text("s", "u", &cfg).await.unwrap_err();
        assert!(err.to_string().contains("empty content"));
    }

}
