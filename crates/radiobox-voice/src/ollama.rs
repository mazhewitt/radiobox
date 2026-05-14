//! Ollama OpenAI-compat client.
//!
//! We POST to `/v1/chat/completions` rather than Ollama's native `/api/chat`
//! because the native `Message` struct has no audio field — only `Images`.
//! The OpenAI-compat handler in Ollama accepts
//! `content: [{ type: "input_audio", input_audio: { data, format } }]`
//! and routes the bytes into the Images slice internally.

use crate::tools::ToolCall;
use crate::types::{Input, VoiceConfig, VoiceError};
use anyhow::{Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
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
/// Reasoning-mode disabled via `reasoning_effort: "low"` and a system-prompt
/// hint. Empirically on Gemma 4 E4B-it through Ollama's OpenAI endpoint
/// (as of 2026-04) this keeps latency in the 700-1200ms warm band; the
/// exact toggle is still under investigation (see task 2.4 / design.md Open
/// Questions).
pub async fn chat(
    input: &Input,
    cfg: &VoiceConfig,
    system_prompt: &str,
    tools: &[Value],
) -> Result<ToolCall> {
    let url = format!(
        "{}/v1/chat/completions",
        cfg.ollama_base_url.trim_end_matches('/')
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(cfg.request_timeout_secs))
        .build()?;

    // Multimodal content. The OpenAI chat API accepts either a plain
    // string or an array of typed content parts. We use:
    // - String when only text is present (cheaper to serialise; preserves
    //   the warm-fast text-only path).
    // - Array when only audio is present (single input_audio part).
    // - Array when both are present — text part FIRST so the model sees
    //   the ASR transcript as the primary signal, then the WAV as a
    //   disambiguation channel for any mistranscriptions.
    let user_content = match (&input.text, &input.audio) {
        (Some(t), None) if !t.is_empty() => Value::String(t.clone()),
        (None, Some(bytes)) => json!([
            {
                "type": "input_audio",
                "input_audio": {
                    "data": B64.encode(bytes),
                    "format": "wav"
                }
            }
        ]),
        (Some(t), Some(bytes)) if !t.is_empty() => json!([
            { "type": "text", "text": t },
            {
                "type": "input_audio",
                "input_audio": {
                    "data": B64.encode(bytes),
                    "format": "wav"
                }
            }
        ]),
        (Some(_t), Some(bytes)) => json!([
            {
                "type": "input_audio",
                "input_audio": {
                    "data": B64.encode(bytes),
                    "format": "wav"
                }
            }
        ]),
        _ => anyhow::bail!("voice intent input is empty: no text and no audio"),
    };

    let body = json!({
        "model": cfg.model,
        "messages": [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": user_content}
        ],
        "tools": tools,
        "tool_choice": "auto",
        "reasoning_effort": "low",
        "keep_alive": cfg.keep_alive,
        "temperature": 0.0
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

/// Call [`chat`] and, on a `VoiceError::NoToolCall` from a multimodal input
/// where text is also present, retry once with audio dropped.
///
/// Why: gemma4:e4b's audio path occasionally returns a prose refusal
/// ("I cannot help with that.") instead of emitting a tool call, even when
/// the same transcript routes cleanly via text-only. The picker-routed
/// scoped dispatches have already trusted the transcript enough to pick a
/// skill — if audio destabilises the LLM call, drop it and retry with
/// text-only rather than failing the turn. Other error variants
/// (OllamaUnreachable, UnknownTool, etc.) are returned as-is.
pub async fn chat_with_text_fallback(
    input: &Input,
    cfg: &VoiceConfig,
    system_prompt: &str,
    tools: &[Value],
) -> Result<ToolCall> {
    let err = match chat(input, cfg, system_prompt, tools).await {
        Ok(call) => return Ok(call),
        Err(e) => e,
    };
    let is_no_tool_call = matches!(
        err.downcast_ref::<VoiceError>(),
        Some(VoiceError::NoToolCall { .. })
    );
    let has_text = input.text.as_deref().map(|t| !t.trim().is_empty()).unwrap_or(false);
    if !is_no_tool_call || input.audio.is_none() || !has_text {
        return Err(err);
    }
    let text_only = Input {
        text: input.text.clone(),
        audio: None,
    };
    chat(&text_only, cfg, system_prompt, tools).await
}

/// Refresh Ollama's keep_alive window for the configured model using the
/// **native** `/api/generate` endpoint.
///
/// We can't use `/v1/chat/completions` for this: empirically (Ollama 0.23.2,
/// 2026-05-10), the OpenAI-compat endpoint silently drops the `keep_alive`
/// body field and falls back to the server default (5 minutes), so the model
/// gets unloaded after 5 min of idle. The native `/api/generate` endpoint
/// honors `keep_alive` correctly.
///
/// Sends `prompt: ""` so Ollama only loads/refreshes the model — no inference.
pub async fn refresh_keep_alive(cfg: &VoiceConfig) -> Result<()> {
    let url = format!(
        "{}/api/generate",
        cfg.ollama_base_url.trim_end_matches('/')
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(cfg.request_timeout_secs))
        .build()?;
    let body = json!({
        "model": cfg.model,
        "prompt": "",
        "stream": false,
        "keep_alive": cfg.keep_alive,
    });
    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|error| map_ollama_send_error(&cfg.ollama_base_url, error))
        .with_context(|| format!("POST {url}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        anyhow::bail!("keep_alive refresh returned {status}: {body}");
    }
    Ok(())
}

/// Send a plain text chat (no tools, no audio) and return the model's reply.
///
/// Used by skills that want Gemma to compose free-form prose from structured
/// input — e.g. weather summarisation. Distinct from [`chat`] because that
/// function is hard-coded to send `tool_definitions()` + `tool_choice: "auto"`
/// and parse a tool call back; threading a "no tools" branch through it
/// complicates the latency-sensitive intent path.
///
/// Targets Ollama's native `/api/chat` endpoint (not the OpenAI-compat
/// `/v1/chat/completions`) so we can pass `think: false`. Gemma 4 emits
/// reasoning into a separate `reasoning` field by default; under
/// `/v1/chat/completions` with a 120-token budget that reasoning fills
/// the entire window and `content` comes back empty (verified on UTM
/// 2026-05-13). `think: false` is only honoured by the native endpoint,
/// so the prose path uses it. The OpenAI-compat endpoint stays for
/// tool-selection (where the response shape we need is `tool_calls`,
/// not free-form prose).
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

/// Issue a trivial "ping" text chat to ensure the model is resident in memory.
/// Returns after the model replies (with any content — we don't care what).
pub async fn warmup(cfg: &VoiceConfig) -> Result<()> {
    let url = format!(
        "{}/v1/chat/completions",
        cfg.ollama_base_url.trim_end_matches('/')
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(cfg.request_timeout_secs))
        .build()?;

    let body = json!({
        "model": cfg.model,
        "messages": [{"role": "user", "content": "ping"}],
        "keep_alive": cfg.keep_alive,
        "max_tokens": 1,
        "temperature": 0.0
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
    let choice = body
        .get("choices")
        .and_then(|c| c.get(0))
        .ok_or_else(|| anyhow::anyhow!("response has no choices: {body}"))?;

    let message = choice
        .get("message")
        .ok_or_else(|| anyhow::anyhow!("choice has no message: {choice}"))?;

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

    // Arguments are OpenAI-style: a JSON-encoded string.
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
    fn parse_standard_openai_response() {
        let body = json!({
            "choices": [
                {
                    "message": {
                        "role": "assistant",
                        "tool_calls": [
                            {
                                "id": "call_1",
                                "type": "function",
                                "function": {
                                    "name": "play_live_radio",
                                    "arguments": "{\"station\":\"Radio 4\",\"heard_text\":\"play Radio 4\"}"
                                }
                            }
                        ]
                    }
                }
            ]
        });
        let tc = parse_tool_call(&body).unwrap();
        assert_eq!(tc.name, "play_live_radio");
        assert_eq!(
            tc.arguments.get("station").unwrap().as_str(),
            Some("Radio 4")
        );
    }

    #[test]
    fn parse_arguments_already_object() {
        let body = json!({
            "choices": [
                {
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
                    }
                }
            ]
        });
        let tc = parse_tool_call(&body).unwrap();
        assert_eq!(tc.name, "now_playing");
    }

    #[tokio::test]
    async fn refresh_keep_alive_posts_to_native_api_with_keep_alive_field() {
        use axum::{routing::post, Json, Router};
        use std::sync::{Arc, Mutex};

        let captured: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
        let tracked = captured.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new().route(
            "/api/generate",
            post(move |Json(body): Json<Value>| {
                let tracked = tracked.clone();
                async move {
                    *tracked.lock().unwrap() = Some(body);
                    Json(json!({ "model": "gemma4:e4b", "done": true, "response": "" }))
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
        refresh_keep_alive(&cfg).await.expect("refresh ok");

        let body = captured.lock().unwrap().clone().expect("server got a body");
        assert_eq!(body["model"], json!("gemma4:e4b"));
        assert_eq!(body["keep_alive"], json!("24h"));
        assert_eq!(body["prompt"], json!(""));
        assert_eq!(body["stream"], json!(false));
    }

    #[test]
    fn prose_reply_errors_as_no_tool_call() {
        let body = json!({
            "choices": [
                {
                    "message": {
                        "role": "assistant",
                        "content": "I'm sorry, I can't help with that."
                    }
                }
            ]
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

    #[tokio::test]
    async fn chat_with_text_fallback_retries_text_only_on_no_tool_call() {
        use axum::{routing::post, Json, Router};
        use std::sync::{Arc, Mutex};

        // First call: model returns a prose refusal (no tool_calls).
        // Second call: model returns a valid tool_call.
        // The helper should retry once with audio dropped, get the tool call.
        let calls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let tracked = calls.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new().route(
            "/v1/chat/completions",
            post(move |Json(body): Json<Value>| {
                let tracked = tracked.clone();
                async move {
                    let mut g = tracked.lock().unwrap();
                    g.push(body);
                    let n = g.len();
                    drop(g);
                    if n == 1 {
                        Json(json!({
                            "choices": [{
                                "message": {
                                    "role": "assistant",
                                    "content": "I cannot help with that."
                                }
                            }]
                        }))
                    } else {
                        Json(json!({
                            "choices": [{
                                "message": {
                                    "role": "assistant",
                                    "tool_calls": [{
                                        "function": {
                                            "name": "start_timer",
                                            "arguments": "{\"duration_secs\":12,\"heard_text\":\"set a 12 second timer\"}"
                                        }
                                    }]
                                }
                            }]
                        }))
                    }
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
        let input = Input {
            text: Some("set a 12 second timer".to_string()),
            audio: Some(vec![0u8; 16]),
        };
        let tc = chat_with_text_fallback(&input, &cfg, "sys", &[])
            .await
            .expect("fallback should succeed");
        assert_eq!(tc.name, "start_timer");

        let recorded = calls.lock().unwrap().clone();
        assert_eq!(recorded.len(), 2, "should have retried once");
        // First call: multimodal (array content with text + input_audio).
        assert!(recorded[0]["messages"][1]["content"].is_array());
        // Second call: text-only (string content).
        assert!(recorded[1]["messages"][1]["content"].is_string());
        assert_eq!(
            recorded[1]["messages"][1]["content"],
            json!("set a 12 second timer")
        );
    }

    #[tokio::test]
    async fn chat_with_text_fallback_no_retry_when_no_audio() {
        use axum::{routing::post, Json, Router};
        use std::sync::{Arc, Mutex};

        let calls: Arc<Mutex<usize>> = Arc::new(Mutex::new(0));
        let tracked = calls.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new().route(
            "/v1/chat/completions",
            post(move |Json(_): Json<Value>| {
                let tracked = tracked.clone();
                async move {
                    *tracked.lock().unwrap() += 1;
                    Json(json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "I cannot help with that."
                            }
                        }]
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
        let input = Input {
            text: Some("set a 12 second timer".to_string()),
            audio: None,
        };
        let err = chat_with_text_fallback(&input, &cfg, "sys", &[])
            .await
            .unwrap_err();
        assert!(err.to_string().contains("did not pick any tool"));
        assert_eq!(*calls.lock().unwrap(), 1, "should not retry");
    }
}
