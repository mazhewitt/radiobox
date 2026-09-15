//! Ollama native `/api/chat` client.
//!
//! Targets Ollama's native chat endpoint (not the OpenAI-compat
//! `/v1/chat/completions`) so that:
//!
//! - The body `keep_alive` field is honoured (the OpenAI-compat shim
//!   silently drops it and falls back to the server default 5-minute
//!   TTL), eliminating the orchestrator-side ping loop.
//! - Each call site can pass `think: bool` to gate Gemma 4's
//!   chain-of-thought. Scoped per-skill calls pass `think: false`
//!   (1–3 tool entity extraction is fine without it, and runs ~7×
//!   faster on `gemma4:e4b-nvfp4`). The aggregator passes
//!   [`AGGREGATOR_THINK`] — see its doc for the history.

use crate::tools::ToolCall;
use crate::types::{Input, VoiceConfig, VoiceError};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::time::Duration;

/// `think` regime for the aggregator (LLM-fallthrough) intent call.
///
/// `tighten-voice-turn-latency-budget` D2 originally kept the aggregator
/// on `think: true` ("12-tool disambiguation needs reasoning"). Prod
/// telemetry 2026-07-07..14 overturned that trade: with the 10 s intent
/// deadline (`RADIOBOX_INTENT_LLM_DEADLINE_SECS`), `think: true` on
/// `gemma4:e4b-nvfp4` timed out on ~half of all aggregator calls
/// (successes cluster at 5–6.5 s; thinking runs blow straight past 10 s
/// → spoken `ollama_unreachable` error). `think: false` answers in
/// well under 1 s; its known disambiguation regressions are recovered by
/// prompt rules instead (see `SHARED_FOOTER` in
/// `radiobox_common::skill_prompts`), gated by the corpus replay
/// (`tests/corpus_replay.rs` — the harness replays whatever this
/// constant says, so flipping it re-runs the gate under the new regime).
pub const AGGREGATOR_THINK: bool = false;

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
/// `think` gates Gemma 4's chain-of-thought. Scoped per-skill call
/// sites pass `false` (1–3 tools — entity extraction is faster and
/// routes correctly without thinking); the aggregator passes
/// [`AGGREGATOR_THINK`].
pub async fn chat(
    input: &Input,
    cfg: &VoiceConfig,
    system_prompt: &str,
    tools: &[Value],
    think: bool,
) -> Result<ToolCall> {
    let url = format!("{}/api/chat", cfg.ollama_base_url.trim_end_matches('/'));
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

    parse_tool_call(&body, tools)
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
pub async fn chat_text(system: &str, user: &str, cfg: &VoiceConfig) -> Result<String> {
    let url = format!("{}/api/chat", cfg.ollama_base_url.trim_end_matches('/'));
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
pub async fn pick_skill(system: &str, user: &str, cfg: &VoiceConfig) -> Result<String> {
    let url = format!("{}/api/chat", cfg.ollama_base_url.trim_end_matches('/'));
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
    let url = format!("{}/api/chat", cfg.ollama_base_url.trim_end_matches('/'));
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

/// The aggregator's static prompt prefix — system prompt + tool schemas —
/// handed to [`warmup_prefix`] so the periodic warm renders the same
/// template prefix as the live aggregator call and the runner's prefix
/// cache keeps those tokens resident between turns.
#[derive(Debug, Clone)]
pub struct WarmPrefix {
    pub system_prompt: String,
    pub tools: Vec<Value>,
}

/// Warm the model AND the aggregator prefix. Body is [`chat`]'s up to the
/// user turn (system prompt, tools, `think: AGGREGATOR_THINK`, temperature
/// 0) with a one-token generation, so Ollama prefills exactly the prefix
/// the next fallthrough turn will send and can serve it from cache.
///
/// Why this exists: the ~9.7k-token aggregator prompt cold-prefills at
/// ~700 tok/s on the M1 Max Mac Studio (~14 s), past any sane intent
/// deadline. The bare-"ping" [`warmup`] keeps the weights loaded but
/// caches none of that prefix; picker and ranker-probe prompts then evict
/// it, and the next aggregator turn pays the full prefill and fails
/// (prod 2026-09-15, three spoken `ollama_unreachable` errors).
pub async fn warmup_prefix(cfg: &VoiceConfig, prefix: &WarmPrefix) -> Result<()> {
    let url = format!("{}/api/chat", cfg.ollama_base_url.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(cfg.request_timeout_secs))
        .build()?;

    let body = json!({
        "model": cfg.model,
        "messages": [
            {"role": "system", "content": prefix.system_prompt},
            {"role": "user", "content": "ping"}
        ],
        "tools": prefix.tools,
        "stream": false,
        "think": AGGREGATOR_THINK,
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
        anyhow::bail!("prefix warmup failed: {status}: {txt}");
    }
    Ok(())
}

fn parse_tool_call(body: &Value, tools: &[Value]) -> Result<ToolCall> {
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
        if let Some(tc) = salvage_prose_tool_call(&prose, tools) {
            // Greppable in journald/Loki — count how often the quant
            // falls back to prose-shaped tool calls.
            eprintln!(
                "radiobox.voice tool_call.salvaged_from_prose name={} content={prose:?}",
                tc.name
            );
            return Ok(tc);
        }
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

    Ok(ToolCall::new(name, arguments))
}

/// Recover a tool call that `gemma4:e4b-nvfp4` (`think: false`) emitted
/// as literal text instead of a structured `tool_calls` entry (observed
/// on now-playing status questions, 2026-07-14). Deliberately narrow:
/// the whole content must be a single call-shaped expression — optional
/// `tool_code:`/`call:` label, a name that exactly matches one of the
/// tools offered in the request, `(…)`/`{…}` arguments, at most a
/// trailing `<…>` pseudo-tag. Anything else (prose sentences, unknown
/// names) stays a NoToolCall error.
fn salvage_prose_tool_call(content: &str, tools: &[Value]) -> Option<ToolCall> {
    let s = content.trim();
    let s = s
        .strip_prefix("tool_code:")
        .or_else(|| s.strip_prefix("call:"))
        .unwrap_or(s)
        .trim_start();

    let open_idx = s.find(['(', '{'])?;
    let name = s[..open_idx].trim();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let known = tools.iter().any(|t| {
        t.get("function")
            .and_then(|f| f.get("name"))
            .and_then(|n| n.as_str())
            == Some(name)
    });
    if !known {
        return None;
    }

    let close = if s.as_bytes()[open_idx] == b'(' {
        ')'
    } else {
        '}'
    };
    let close_idx = s.rfind(close)?;
    let inner = &s[open_idx + 1..close_idx];
    let trailing = s[close_idx + 1..].trim();
    if !trailing.is_empty() && !trailing.starts_with('<') {
        return None;
    }

    let arguments = parse_salvaged_args(inner)?;
    Some(ToolCall::salvaged(name.to_string(), arguments))
}

/// Parse the argument list of a prose-shaped tool call into a JSON
/// object. Accepts `key='v'` / `key="v"` / `key:<|"|>v<|"|>` / bare
/// scalars, separated by commas. Returns None on anything it does not
/// fully understand — a partial parse must not become a dispatch.
fn parse_salvaged_args(inner: &str) -> Option<Value> {
    let mut args = serde_json::Map::new();
    let mut rest = inner.trim();
    while !rest.is_empty() {
        // key
        let key_len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        if key_len == 0 {
            return None;
        }
        let key = &rest[..key_len];
        rest = rest[key_len..].trim_start();
        rest = rest.strip_prefix([':', '=']).map(str::trim_start)?;

        // value
        let (value, after) = if let Some(r) = rest.strip_prefix("<|\"|>") {
            let end = r.find("<|\"|>")?;
            (Value::String(r[..end].to_string()), &r[end + 5..])
        } else if let Some(quote) = rest.chars().next().filter(|&c| c == '\'' || c == '"') {
            let r = &rest[1..];
            let mut out = String::new();
            let mut chars = r.char_indices();
            let mut end = None;
            while let Some((i, c)) = chars.next() {
                if c == '\\' {
                    let (_, escaped) = chars.next()?;
                    out.push(escaped);
                } else if c == quote {
                    end = Some(i);
                    break;
                } else {
                    out.push(c);
                }
            }
            (Value::String(out), &r[end? + 1..])
        } else {
            let end = rest.find(',').unwrap_or(rest.len());
            let raw = rest[..end].trim();
            if raw.is_empty() {
                return None;
            }
            let v = serde_json::from_str::<Value>(raw)
                .unwrap_or_else(|_| Value::String(raw.to_string()));
            (v, &rest[end..])
        };
        args.insert(key.to_string(), value);

        rest = after.trim_start();
        if let Some(r) = rest.strip_prefix(',') {
            rest = r.trim_start();
        } else if !rest.is_empty() {
            return None;
        }
    }
    Some(Value::Object(args))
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
        let tc = parse_tool_call(&body, &[]).unwrap();
        assert_eq!(tc.name, "play_live_radio");
        assert_eq!(
            tc.arguments.get("station").unwrap().as_str(),
            Some("Radio 4")
        );
        // `salvaged-state-change-announce-undo`: the structured happy path
        // must never carry the low-trust flag.
        assert!(
            !tc.salvaged,
            "structured tool_calls response must not be marked salvaged"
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
        let tc = parse_tool_call(&body, &[]).unwrap();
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
        assert!(
            content.is_string(),
            "content must be a JSON string, got {content}"
        );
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
        let err = parse_tool_call(&body, &sample_tools()).unwrap_err();
        assert!(err.to_string().contains("did not pick any tool"));
    }

    fn sample_tools() -> Vec<Value> {
        vec![
            json!({"type": "function", "function": {"name": "now_playing"}}),
            json!({"type": "function", "function": {"name": "start_timer"}}),
        ]
    }

    // ── Prose tool-call salvage ──────────────────────────────────────
    //
    // `gemma4:e4b-nvfp4` under `think: false` sometimes emits its tool
    // pick as literal text in `message.content` instead of a structured
    // `tool_calls` entry (observed on now-playing status questions,
    // 2026-07-14 — deterministic per utterance, format varies per
    // session state). Salvage the observed shapes; anything else must
    // still surface as NoToolCall.

    #[test]
    fn salvages_pythonish_prose_tool_call() {
        let body = json!({
            "message": {
                "role": "assistant",
                "content": "now_playing(heard_text='Jarvis, what\\'s playing?')"
            }
        });
        let tc = parse_tool_call(&body, &sample_tools()).unwrap();
        assert_eq!(tc.name, "now_playing");
        assert_eq!(
            tc.arguments.get("heard_text").unwrap().as_str(),
            Some("Jarvis, what's playing?")
        );
    }

    #[test]
    fn salvages_call_prefixed_brace_prose_tool_call() {
        let body = json!({
            "message": {
                "role": "assistant",
                "content": "call:now_playing{heard_text:\"What's playing?\"}"
            }
        });
        let tc = parse_tool_call(&body, &sample_tools()).unwrap();
        assert_eq!(tc.name, "now_playing");
        assert_eq!(
            tc.arguments.get("heard_text").unwrap().as_str(),
            Some("What's playing?")
        );
    }

    #[test]
    fn salvages_tool_code_prose_with_quote_token_leakage() {
        // Gemma's quote-token leakage plus a trailing pseudo-tag.
        let body = json!({
            "message": {
                "role": "assistant",
                "content": "tool_code:now_playing{heard_text:<|\"|>Jarvis, what's playing?<|\"|>}<tool_call|>"
            }
        });
        let tc = parse_tool_call(&body, &sample_tools()).unwrap();
        assert_eq!(tc.name, "now_playing");
        assert_eq!(
            tc.arguments.get("heard_text").unwrap().as_str(),
            Some("Jarvis, what's playing?")
        );
    }

    #[test]
    fn salvage_parses_bare_scalar_arguments() {
        let body = json!({
            "message": {
                "role": "assistant",
                "content": "start_timer(duration_secs=600, heard_text='for 10 minutes.')"
            }
        });
        let tc = parse_tool_call(&body, &sample_tools()).unwrap();
        assert_eq!(tc.name, "start_timer");
        assert_eq!(
            tc.arguments.get("duration_secs").unwrap().as_i64(),
            Some(600)
        );
        assert_eq!(
            tc.arguments.get("heard_text").unwrap().as_str(),
            Some("for 10 minutes.")
        );
    }

    #[test]
    fn salvaged_tool_call_is_marked_low_trust() {
        // `salvaged-state-change-announce-undo`: a call recovered from
        // prose (the F4/F5 mechanism — Gemma emitting a call-shaped
        // string instead of a structured tool_calls entry) must carry
        // the low-trust `salvaged` flag so dispatchers downstream (e.g.
        // TimerSkill) can gate the confirmation.
        let body = json!({
            "message": {
                "role": "assistant",
                "content": "start_timer(duration_secs=1500, heard_text='forward wine, 25 minutes.')"
            }
        });
        let tc = parse_tool_call(&body, &sample_tools()).unwrap();
        assert_eq!(tc.name, "start_timer");
        assert!(
            tc.salvaged,
            "prose-recovered tool call must be marked salvaged"
        );
    }

    #[test]
    fn salvage_rejects_unknown_tool_names() {
        // Prose that merely looks like a call to something we never
        // offered must stay a NoToolCall error, not become a dispatch.
        let body = json!({
            "message": {
                "role": "assistant",
                "content": "self_destruct(now='yes')"
            }
        });
        let err = parse_tool_call(&body, &sample_tools()).unwrap_err();
        assert!(err.to_string().contains("did not pick any tool"));
    }

    #[test]
    fn salvage_rejects_prose_with_embedded_call_shape() {
        // A sentence that happens to contain a call-shaped fragment is
        // conversation, not a tool call.
        let body = json!({
            "message": {
                "role": "assistant",
                "content": "You could try now_playing(heard_text='hi') to check."
            }
        });
        let err = parse_tool_call(&body, &sample_tools()).unwrap_err();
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
