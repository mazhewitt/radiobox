use std::sync::Arc;
use std::time::Instant;

use axum::extract::{Multipart, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_asr_client::AsrClientError;
use radiobox_common::span::{current_turn_id, run_with_turn_id, SpanGuard};
use radiobox_common::tool_schemas::{
    tool_definitions, AddToShoppingListArgs, PlayAudioArgs, PlayLiveRadioArgs,
    PlaybackControlArgs, PlaybackControlRequestAction, SearchBbcSoundsArgs,
};
use radiobox_common::types::ContentType;
use radiobox_common::TURN_ID_HEADER;
use radiobox_voice::{
    resolve::resolve as resolve_command, Command, Input, ResolvedCommand, ResolvedPlayable,
    VoiceConfig, VoiceError,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::config::AsrFallback;
use crate::health::{
    dependency_health, dependency_health_tts, dependency_health_whatsapp, DependencyKey,
};
use crate::intent_regex;
use crate::resolve::{self, PlaybackEnvelope};
use crate::server::{HealthResponse, NowPlayingState, OrchestratorHealth, ServerState};
use crate::tts::{TtsAttempts, TtsDiagnostic};
use crate::whatsapp::{normalize_item, BridgeError};

pub fn router(state: Arc<ServerState>) -> Router {
    Router::new()
        .route("/health", get(get_health))
        .route("/mcp/tools", get(get_tool_schemas))
        .route("/mcp/tools/now_playing", get(get_now_playing))
        .route("/mcp/tools/:tool", post(post_tool))
        .route("/listening/start", post(post_listening_start))
        .route("/listen", post(post_listen))
        .route("/say", post(post_say))
        .route("/voice/warmup", post(post_voice_warmup))
        .with_state(state)
}

#[derive(Debug, Serialize)]
struct Envelope<T>
where
    T: Serialize,
{
    ok: bool,
    tool: Option<String>,
    result: Option<T>,
    error: Option<ErrorBody>,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    kind: String,
    message: String,
}

#[derive(Debug)]
pub(crate) enum AppError {
    Validation {
        tool: Option<String>,
        message: String,
    },
    UnknownEntity {
        tool: String,
        message: String,
    },
    ResolverUnreachable {
        tool: Option<String>,
        message: String,
    },
    OllamaUnreachable {
        tool: Option<String>,
        message: String,
    },
    ResolveFailed {
        tool: Option<String>,
        message: String,
    },
    PlaybackFailed {
        tool: Option<String>,
        message: String,
    },
    Internal {
        tool: Option<String>,
        message: String,
    },
    WhatsAppUnreachable {
        tool: Option<String>,
        message: String,
    },
    WhatsAppSendFailed {
        tool: Option<String>,
        message: String,
    },
}

impl AppError {
    fn validation(tool: impl Into<Option<String>>, message: impl Into<String>) -> Self {
        Self::Validation {
            tool: tool.into(),
            message: message.into(),
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            AppError::Validation { .. } => "validation",
            AppError::UnknownEntity { .. } => "unknown_entity",
            AppError::ResolverUnreachable { .. } => "resolver_unreachable",
            AppError::OllamaUnreachable { .. } => "ollama_unreachable",
            AppError::ResolveFailed { .. } => "resolve_failed",
            AppError::PlaybackFailed { .. } => "playback_failed",
            AppError::Internal { .. } => "internal",
            AppError::WhatsAppUnreachable { .. } => "whatsapp_unreachable",
            AppError::WhatsAppSendFailed { .. } => "whatsapp_send_failed",
        }
    }

    fn message(&self) -> &str {
        match self {
            AppError::Validation { message, .. }
            | AppError::UnknownEntity { message, .. }
            | AppError::ResolverUnreachable { message, .. }
            | AppError::OllamaUnreachable { message, .. }
            | AppError::ResolveFailed { message, .. }
            | AppError::PlaybackFailed { message, .. }
            | AppError::Internal { message, .. }
            | AppError::WhatsAppUnreachable { message, .. }
            | AppError::WhatsAppSendFailed { message, .. } => message,
        }
    }

    fn tool(&self) -> Option<String> {
        match self {
            AppError::Validation { tool, .. }
            | AppError::ResolverUnreachable { tool, .. }
            | AppError::OllamaUnreachable { tool, .. }
            | AppError::ResolveFailed { tool, .. }
            | AppError::PlaybackFailed { tool, .. }
            | AppError::Internal { tool, .. }
            | AppError::WhatsAppUnreachable { tool, .. }
            | AppError::WhatsAppSendFailed { tool, .. } => tool.clone(),
            AppError::UnknownEntity { tool, .. } => Some(tool.clone()),
        }
    }

    fn status(&self) -> StatusCode {
        match self {
            AppError::Validation { .. } => StatusCode::BAD_REQUEST,
            AppError::UnknownEntity { .. } => StatusCode::NOT_FOUND,
            AppError::ResolverUnreachable { .. }
            | AppError::OllamaUnreachable { .. }
            | AppError::WhatsAppUnreachable { .. } => StatusCode::SERVICE_UNAVAILABLE,
            AppError::ResolveFailed { .. }
            | AppError::PlaybackFailed { .. }
            | AppError::WhatsAppSendFailed { .. } => StatusCode::BAD_GATEWAY,
            AppError::Internal { .. } => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = self.status();
        let body = Envelope::<Value> {
            ok: false,
            tool: self.tool(),
            result: None,
            error: Some(ErrorBody {
                kind: self.kind().to_string(),
                message: self.message().to_string(),
            }),
        };
        (status, Json(body)).into_response()
    }
}

fn ok<T>(tool: Option<&str>, result: T) -> Json<Envelope<T>>
where
    T: Serialize,
{
    Json(Envelope {
        ok: true,
        tool: tool.map(ToString::to_string),
        result: Some(result),
        error: None,
    })
}

async fn get_tool_schemas() -> Json<Vec<Value>> {
    Json(tool_definitions())
}

async fn get_health(State(state): State<Arc<ServerState>>) -> Json<HealthResponse> {
    eprintln!("[health] check requested — 11.3 smoke marker");
    let ollama = dependency_health(&state, DependencyKey::Ollama).await;
    let resolver = dependency_health(&state, DependencyKey::Resolver).await;
    let tts = dependency_health_tts(&state).await;
    let whatsapp = dependency_health_whatsapp(&state).await;

    Json(HealthResponse {
        orchestrator: OrchestratorHealth {
            running: true,
            version: state.version.to_string(),
            started_at: state.started_at.clone(),
        },
        ollama,
        resolver,
        tts,
        whatsapp,
    })
}

async fn get_now_playing(
    State(state): State<Arc<ServerState>>,
) -> Result<impl IntoResponse, AppError> {
    let envelope: Value = resolve::playback_state(state.config.as_ref())
        .await
        .map_err(|err| map_resolver_error(Some("now_playing".to_string()), err.to_string()))?;
    let mut current = state.last_playback.read().await.clone();
    if let Some(s) = envelope.get("state").and_then(Value::as_str) {
        current.state = s.to_string();
    }
    if let Some(t) = envelope.get("title").and_then(Value::as_str) {
        current.title = Some(t.to_string());
    }
    if let Some(src) = envelope.get("source").and_then(Value::as_str) {
        current.source = Some(src.to_string());
    }
    if let Some(tier) = envelope.get("tier").and_then(Value::as_str) {
        current.tier = Some(tier.to_string());
    }
    current.media_time = envelope.get("position_s").and_then(Value::as_f64);
    current.duration = envelope.get("duration_s").and_then(Value::as_f64);
    Ok(ok(Some("now_playing"), current))
}

async fn post_tool(
    State(state): State<Arc<ServerState>>,
    Path(tool): Path<String>,
    payload: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Result<impl IntoResponse, AppError> {
    let body = payload
        .map_err(|err| AppError::validation(Some(tool.clone()), err.body_text()))?
        .0;

    match tool.as_str() {
        "play_live_radio" => {
            let args: PlayLiveRadioArgs = serde_json::from_value(body)
                .map_err(|err| AppError::validation(Some(tool.clone()), err.to_string()))?;
            let result = execute_resolve_and_play(
                &state,
                "play_live_radio",
                ContentType::LiveRadio,
                &args.station,
                Some(args.heard_text),
            )
            .await?;
            Ok(ok(Some("play_live_radio"), result))
        }
        "play_audio" => {
            let args: PlayAudioArgs = serde_json::from_value(body)
                .map_err(|err| AppError::validation(Some(tool.clone()), err.to_string()))?;
            let result = execute_resolve_and_play(
                &state,
                "play_audio",
                ContentType::Audio,
                &args.name,
                Some(args.heard_text),
            )
            .await?;
            Ok(ok(Some("play_audio"), result))
        }
        "search_bbc_sounds" => {
            let args: SearchBbcSoundsArgs = serde_json::from_value(body)
                .map_err(|err| AppError::validation(Some(tool.clone()), err.to_string()))?;
            let snapshot = resolve::search(state.config.as_ref(), &args.query)
                .await
                .map_err(|err| map_resolver_error(Some(tool.clone()), err.to_string()))?;
            let results = snapshot
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(ToString::to_string)
                .collect::<Vec<_>>();
            Ok(ok(
                Some("search_bbc_sounds"),
                json!({
                    "heard_text": args.heard_text,
                    "query": args.query,
                    "results": results,
                    "snapshot": snapshot,
                }),
            ))
        }
        "playback_control" => {
            let args: PlaybackControlArgs = serde_json::from_value(body)
                .map_err(|err| AppError::validation(Some(tool.clone()), err.to_string()))?;
            let result = execute_playback_control(&state, args.action).await?;
            Ok(ok(Some("playback_control"), result))
        }
        "add_to_shopping_list" => {
            let args: AddToShoppingListArgs = serde_json::from_value(body)
                .map_err(|err| AppError::validation(Some(tool.clone()), err.to_string()))?;
            let result = execute_add_to_shopping_list(&state, &args.item).await?;
            Ok(ok(Some("add_to_shopping_list"), result))
        }
        other => Err(AppError::Validation {
            tool: Some(other.to_string()),
            message: format!("unknown MCP tool: {other}"),
        }),
    }
}

#[derive(serde::Deserialize)]
struct SayRequest {
    text: String,
}

async fn post_say(
    headers: HeaderMap,
    State(state): State<Arc<ServerState>>,
    payload: Result<Json<SayRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let (turn_id, origin) = extract_turn_id(&headers);
    run_with_turn_id(turn_id, async move {
        let mut recv_span = SpanGuard::start("orchestrator", "orch.recv", turn_id);
        if origin == "self" {
            recv_span.set_attr("turn_id_origin", "self");
        }
        let request = match payload {
            Ok(payload) => payload.0,
            Err(err) => {
                recv_span.set_attr("ok", false);
                recv_span.end(false);
                let error = AppError::validation(None, err.body_text());
                return voice_error_response(&state, error, None, None).await;
            }
        };

        let voice_cfg = VoiceConfig::default();
        let resolved =
            match radiobox_voice::intent(Input::Text(request.text), &voice_cfg).await {
                Ok(resolved) => resolved,
                Err(err) => {
                    recv_span.set_attr("outcome", err.to_string().as_str());
                    recv_span.end(false);
                    let error = map_voice_error(err, None);
                    return voice_error_response(&state, error, None, None).await;
                }
            };
        let intent_kind = resolved_playable_kind(&resolved.playable);
        recv_span.set_attr("intent", intent_kind);
        let response = process_resolved_listen(&state, resolved).await;
        recv_span.end(response.status().is_success());
        response
    })
    .await
}

async fn post_listen(
    headers: HeaderMap,
    State(state): State<Arc<ServerState>>,
    mut multipart: Multipart,
) -> Response {
    let (turn_id, origin) = extract_turn_id(&headers);
    run_with_turn_id(turn_id, async move {
        let started_at = Instant::now();
        let mut recv_span = SpanGuard::start("orchestrator", "orch.recv", turn_id);
        if origin == "self" {
            recv_span.set_attr("turn_id_origin", "self");
        }

        let mut source = "cli".to_string();
        let mut capture_ms: Option<String> = None;
        let mut wake_confidence: Option<String> = None;
        let mut wake_model: Option<String> = None;
        let mut bytes = None;
        loop {
            let field = match multipart.next_field().await {
                Ok(Some(field)) => field,
                Ok(None) => break,
                Err(err) => {
                    recv_span.end(false);
                    let err_msg = err.to_string();
                    let error = AppError::validation(None, err_msg.clone());
                    let response =
                        finalize_listen_error(&state, error, None, None, true).await;
                    record_listen_activation(
                        &state,
                        turn_id,
                        Some(Vec::new()),
                        None,
                        crate::activations::IntentVia::None,
                        None,
                        None,
                        crate::activations::Outcome::Error,
                        started_at,
                        Some(err_msg),
                    );
                    return response;
                }
            };
            let field_name = field.name().map(ToString::to_string);
            let data = match field.bytes().await {
                Ok(data) => data,
                Err(err) => {
                    recv_span.end(false);
                    let err_msg = err.to_string();
                    let error = AppError::validation(None, err_msg.clone());
                    let response =
                        finalize_listen_error(&state, error, None, None, true).await;
                    record_listen_activation(
                        &state,
                        turn_id,
                        Some(Vec::new()),
                        None,
                        crate::activations::IntentVia::None,
                        None,
                        None,
                        crate::activations::Outcome::Error,
                        started_at,
                        Some(err_msg),
                    );
                    return response;
                }
            };
            match field_name.as_deref() {
                Some("file") => bytes = Some(data.to_vec()),
                Some("source") => source = String::from_utf8_lossy(&data).trim().to_string(),
                Some("capture_ms") => {
                    capture_ms = Some(String::from_utf8_lossy(&data).trim().to_string())
                }
                Some("wake_confidence") => {
                    wake_confidence = Some(String::from_utf8_lossy(&data).trim().to_string())
                }
                Some("wake_model") => {
                    wake_model = Some(String::from_utf8_lossy(&data).trim().to_string())
                }
                _ => {}
            }
        }

        if source.is_empty() {
            source = "cli".to_string();
        }

        let bytes = match bytes {
            Some(bytes) => bytes,
            None => {
                recv_span.end(false);
                let err_msg = "multipart body must include a WAV file";
                let error = AppError::validation(None, err_msg);
                let response =
                    finalize_listen_error(&state, error, None, None, true).await;
                record_listen_activation(
                    &state,
                    turn_id,
                    Some(Vec::new()),
                    None,
                    crate::activations::IntentVia::None,
                    None,
                    None,
                    crate::activations::Outcome::Error,
                    started_at,
                    Some(err_msg.to_string()),
                );
                return response;
            }
        };

        tracing::info!(
            source = %source,
            capture_ms = %capture_ms.as_deref().unwrap_or("-"),
            wake_confidence = %wake_confidence.as_deref().unwrap_or("-"),
            wake_model = %wake_model.as_deref().unwrap_or("-"),
            wav_bytes = bytes.len(),
            "[listen] processing audio payload"
        );

        // Cheap clone only when capture is on; avoids paying the alloc for hosts
        // that opted out. Bytes are typically ≤400 kB.
        let wav_for_record = state
            .activation_writer
            .enabled()
            .then(|| bytes.clone());

        // ASR fast-path: transcribe → regex pre-parser → dispatch directly,
        // skipping gemma. Outcomes:
        //   - Dispatched: regex matched, run resolver + dispatch and return.
        //   - FallThroughAudio: regex miss OR (ASR failed AND fallback=GemmaAudio).
        //   - FallThroughText: ASR failed AND fallback=GemmaText (placeholder).
        //   - ServeError: ASR failed AND fallback=Error (return 503).
        let mut asr_info: Option<crate::activations::AsrInfo> = None;
        let voice_input = if state.config.asr_enabled {
            match try_asr_fast_path(&state, &bytes, turn_id).await {
                AsrOutcome::Dispatched(resolved, info) => {
                    let intent_kind = resolved_playable_kind(&resolved.playable);
                    recv_span.set_attr("intent", intent_kind);
                    recv_span.set_attr("path", "asr_regex");
                    let tool = resolved_tool_name(&resolved).to_string();
                    let args = activation_args_from_resolved(&resolved);
                    let response = process_resolved_listen(&state, resolved).await;
                    let success = response.status().is_success();
                    recv_span.end(success);
                    record_listen_activation(
                        &state,
                        turn_id,
                        wav_for_record,
                        Some(info),
                        crate::activations::IntentVia::Regex,
                        Some(tool),
                        Some(args),
                        outcome_for_status(response.status()),
                        started_at,
                        None,
                    );
                    return response;
                }
                AsrOutcome::ServeError(response) => {
                    recv_span.end(false);
                    record_listen_activation(
                        &state,
                        turn_id,
                        wav_for_record,
                        None,
                        crate::activations::IntentVia::None,
                        None,
                        None,
                        crate::activations::Outcome::Error,
                        started_at,
                        Some("asr unavailable".to_string()),
                    );
                    return response;
                }
                AsrOutcome::FallThroughText(text) => Input::Text(text),
                AsrOutcome::FallThroughAudio(maybe_info) => {
                    asr_info = maybe_info;
                    Input::Audio(bytes)
                }
            }
        } else {
            Input::Audio(bytes)
        };

        let voice_cfg = VoiceConfig::default();
        let resolved = match radiobox_voice::intent(voice_input, &voice_cfg).await {
            Ok(resolved) => {
                tracing::info!(
                    tool = %resolved_tool_name(&resolved),
                    heard_text = %resolved.heard_text,
                    "[listen] voice intent resolved"
                );
                resolved
            }
            Err(err) => {
                tracing::warn!(
                    source = %source,
                    error = %err,
                    error_chain = ?err,
                    "[listen] voice intent failed"
                );
                let should_speak_error_tts =
                    !suppress_wakeword_no_toolcall_error_tts(&source, &err);
                recv_span.set_attr("outcome", err.to_string().as_str());
                recv_span.end(false);
                let err_msg = err.to_string();
                let error = map_voice_error(err, None);
                let response = finalize_listen_error(
                    &state,
                    error,
                    None,
                    None,
                    should_speak_error_tts,
                )
                .await;
                record_listen_activation(
                    &state,
                    turn_id,
                    wav_for_record,
                    asr_info,
                    crate::activations::IntentVia::None,
                    None,
                    None,
                    crate::activations::Outcome::Error,
                    started_at,
                    Some(err_msg),
                );
                return response;
            }
        };

        let intent_kind = resolved_playable_kind(&resolved.playable);
        recv_span.set_attr("intent", intent_kind);
        let tool = resolved_tool_name(&resolved).to_string();
        let args = activation_args_from_resolved(&resolved);
        let response = process_resolved_listen(&state, resolved).await;
        let success = response.status().is_success();
        recv_span.end(success);
        record_listen_activation(
            &state,
            turn_id,
            wav_for_record,
            asr_info,
            crate::activations::IntentVia::Llm,
            Some(tool),
            Some(args),
            outcome_for_status(response.status()),
            started_at,
            None,
        );
        response
    })
    .await
}

fn outcome_for_status(status: StatusCode) -> crate::activations::Outcome {
    if status.is_success() {
        crate::activations::Outcome::Success
    } else {
        crate::activations::Outcome::Error
    }
}

/// Build the structured `args` value for an activation record from a
/// resolved voice command. Mirrors the MCP tool contract.
fn activation_args_from_resolved(resolved: &ResolvedCommand) -> Value {
    use radiobox_voice::PlaybackAction;
    match &resolved.playable {
        ResolvedPlayable::LiveStation(id) => json!({ "station": id }),
        ResolvedPlayable::Audio(name) => json!({ "name": name }),
        ResolvedPlayable::Search(query) => json!({ "query": query }),
        ResolvedPlayable::Playback(action) => {
            let s = match action {
                PlaybackAction::Pause => "pause",
                PlaybackAction::Resume => "resume",
                PlaybackAction::Stop => "stop",
                PlaybackAction::VolumeUp => "volume_up",
                PlaybackAction::VolumeDown => "volume_down",
                PlaybackAction::Next => "next",
                PlaybackAction::Previous => "previous",
            };
            json!({ "action": s })
        }
        ResolvedPlayable::NowPlaying => json!({}),
        ResolvedPlayable::AddToShoppingList(item) => json!({ "item": item }),
        ResolvedPlayable::StartTimer { duration_secs } => json!({ "duration_secs": duration_secs }),
        ResolvedPlayable::CancelTimer => json!({}),
        ResolvedPlayable::PauseTimer => json!({}),
        ResolvedPlayable::ResumeTimer => json!({}),
        ResolvedPlayable::ExtendTimer { delta_secs } => json!({ "delta_secs": delta_secs }),
        ResolvedPlayable::QueryTimer => json!({}),
        ResolvedPlayable::StopEverything => json!({}),
    }
}

/// Build and submit an activation event. Fire-and-forget. No-op when the
/// writer is disabled or `wav` is `None` (e.g. capture opted out).
#[allow(clippy::too_many_arguments)]
fn record_listen_activation(
    state: &Arc<ServerState>,
    turn_id: Uuid,
    wav: Option<Vec<u8>>,
    asr: Option<crate::activations::AsrInfo>,
    via: crate::activations::IntentVia,
    command: Option<String>,
    args: Option<Value>,
    outcome: crate::activations::Outcome,
    started_at: Instant,
    error: Option<String>,
) {
    if !state.activation_writer.enabled() {
        return;
    }
    let wav = match wav {
        Some(w) => w,
        None => return,
    };
    let event = crate::activations::ActivationEvent {
        turn_id,
        recorded_at: chrono::Utc::now(),
        wav,
        asr,
        intent: crate::activations::IntentInfo {
            skill: "monolithic".to_string(),
            via,
            command,
            args,
        },
        outcome,
        total_ms: started_at.elapsed().as_millis() as u64,
        error,
    };
    state.activation_writer.record(event);
}

/// Outcome of the ASR fast-path attempt. See `post_listen` for how each is
/// consumed. The activations buffer (`activations.rs`) reads back the ASR
/// transcript via the embedded `AsrInfo` — `Dispatched` always carries it;
/// `FallThroughAudio` carries it when ASR succeeded but regex missed.
enum AsrOutcome {
    /// Regex matched and the resolver succeeded — dispatch this command.
    Dispatched(ResolvedCommand, crate::activations::AsrInfo),
    /// Continue to the existing audio→gemma path with the original WAV.
    /// Triggered by a regex miss (carries `Some(AsrInfo)`) or by an ASR
    /// failure under `RADIOBOX_ASR_FALLBACK=gemma_audio` (carries `None`).
    FallThroughAudio(Option<crate::activations::AsrInfo>),
    /// Continue with a placeholder text input. Diagnostic; only emitted when
    /// `RADIOBOX_ASR_FALLBACK=gemma_text` after an ASR failure.
    FallThroughText(String),
    /// Return this 5xx response to the satellite. Only emitted when
    /// `RADIOBOX_ASR_FALLBACK=error`.
    ServeError(Response),
}

/// Run ASR + regex pre-parser. Emits `voice.asr` and `voice.regex_match` spans
/// per the latency-observability delta.
async fn try_asr_fast_path(
    state: &Arc<ServerState>,
    wav: &[u8],
    turn_id: Uuid,
) -> AsrOutcome {
    let cfg = &state.config;
    let mut asr_span = SpanGuard::start("orchestrator", "voice.asr", turn_id);
    asr_span.set_attr("url", cfg.asr_url.clone());
    asr_span.set_attr("timeout_ms", cfg.asr_timeout_ms as i64);

    let resp = radiobox_asr_client::transcribe(
        &cfg.asr_url,
        wav,
        &turn_id.to_string(),
        cfg.asr_timeout_ms,
    )
    .await;

    let asr_info = match resp {
        Ok(r) => {
            asr_span.set_attr("transcript_len", r.transcript.len() as i64);
            asr_span.set_attr("dur_ms_server", r.dur_ms as i64);
            asr_span.set_attr("model_id", r.model_id.clone());
            asr_span.end(true);
            crate::activations::AsrInfo {
                engine: r.model_id,
                transcript: r.transcript.trim().to_lowercase(),
                dur_ms_server: r.dur_ms as u32,
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "[listen] ASR fast-path failed");
            asr_span.set_attr("error", err.to_string());
            asr_span.end(false);
            return outcome_for_asr_error(cfg.asr_fallback, &err);
        }
    };
    let transcript = asr_info.transcript.clone();

    // Regex pre-parser + resolve. Span emission stays here; the dispatch
    // decision lives in `outcome_for_transcript` so tests can hit it directly.
    let mut regex_span = SpanGuard::start("orchestrator", "voice.regex_match", turn_id);
    let matched: Option<Command> = intent_regex::match_command(&transcript);
    regex_span.set_attr("matched", matched.is_some());
    regex_span.set_attr(
        "tool",
        matched
            .as_ref()
            .map(|c| c.tool_name())
            .unwrap_or("none")
            .to_string(),
    );

    let outcome = match matched {
        Some(cmd) => match resolve_command(cmd) {
            Ok(resolved) => {
                regex_span.set_attr("resolved", true);
                regex_span.end(true);
                AsrOutcome::Dispatched(resolved, asr_info)
            }
            Err(err) => {
                regex_span.set_attr("resolved", false);
                regex_span.set_attr("resolve_err", err.to_string());
                regex_span.end(false);
                tracing::warn!(error = %err, "[listen] regex match failed to resolve; falling through to gemma");
                AsrOutcome::FallThroughAudio(Some(asr_info))
            }
        },
        None => {
            regex_span.end(true);
            tracing::info!(
                transcript_len = transcript.len(),
                "[listen] regex pre-parser miss; falling through to gemma"
            );
            AsrOutcome::FallThroughAudio(Some(asr_info))
        }
    };

    outcome
}

/// Pure mapping from `RADIOBOX_ASR_FALLBACK` config to the dispatch outcome
/// when the ASR call itself failed (gRPC unreachable, timeout, server error).
/// Extracted so tests can lock the wiring without spinning up a server.
fn outcome_for_asr_error(fallback: AsrFallback, err: &AsrClientError) -> AsrOutcome {
    match fallback {
        AsrFallback::GemmaAudio => AsrOutcome::FallThroughAudio(None),
        AsrFallback::GemmaText => {
            AsrOutcome::FallThroughText("audio transcription unavailable".to_string())
        }
        AsrFallback::Error => AsrOutcome::ServeError(
            AppError::Internal {
                tool: None,
                message: format!("ASR unavailable: {err}"),
            }
            .into_response(),
        ),
    }
}

#[cfg(test)]
mod asr_fast_path_tests {
    //! Lock the dispatch wiring of the ASR fast-path. The full async path
    //! (`try_asr_fast_path`) needs a live gRPC server and is exercised by
    //! task 8.x in production. These tests cover the pure-logic seams so a
    //! refactor that breaks the join fails locally.
    use super::*;
    use radiobox_voice::{Command, ResolvedPlayable};

    fn stub_asr_info() -> crate::activations::AsrInfo {
        crate::activations::AsrInfo {
            engine: "test/stub".into(),
            transcript: "stub".into(),
            dur_ms_server: 0,
        }
    }

    fn matched_resolved(transcript: &str) -> AsrOutcome {
        match intent_regex::match_command(transcript) {
            Some(cmd) => match resolve_command(cmd) {
                Ok(resolved) => AsrOutcome::Dispatched(resolved, stub_asr_info()),
                Err(_) => AsrOutcome::FallThroughAudio(Some(stub_asr_info())),
            },
            None => AsrOutcome::FallThroughAudio(Some(stub_asr_info())),
        }
    }

    #[test]
    fn closed_set_play_radio_dispatches() {
        // Mirrors the post-transcript half of try_asr_fast_path on the happy path.
        match matched_resolved("play radio four") {
            AsrOutcome::Dispatched(resolved, _) => match &resolved.playable {
                ResolvedPlayable::LiveStation(id) => {
                    assert_eq!(id, "bbc_radio_fourfm");
                }
                other => panic!("expected LiveStation, got {:?}", other),
            },
            other => panic!("expected Dispatched, got: {}", outcome_kind(&other)),
        }
    }

    #[test]
    fn bare_stop_dispatches_to_playback_control() {
        match matched_resolved("stop") {
            AsrOutcome::Dispatched(resolved, _) => {
                assert!(matches!(resolved.playable, ResolvedPlayable::Playback(_)));
            }
            other => panic!("expected Dispatched, got: {}", outcome_kind(&other)),
        }
    }

    #[test]
    fn open_ended_transcript_falls_through() {
        // No regex match → fall through to gemma audio path.
        let outcome = matched_resolved("find something funny on radio 4 for the drive home");
        assert!(matches!(outcome, AsrOutcome::FallThroughAudio(_)));
    }

    #[test]
    fn unknown_station_after_match_falls_through() {
        // The regex matches "play radio xyzzy" → resolve fails → fall through.
        // Locks the "regex matched but resolve failed" path.
        let outcome = matched_resolved("play radio xyzzy");
        assert!(
            matches!(outcome, AsrOutcome::FallThroughAudio(_)),
            "expected fall-through on unresolvable station"
        );
    }

    #[test]
    fn timer_transcript_dispatches_to_start_timer() {
        match matched_resolved("set a 10 minute timer") {
            AsrOutcome::Dispatched(resolved, _) => match resolved.playable {
                ResolvedPlayable::StartTimer { duration_secs } => {
                    assert_eq!(duration_secs, 600);
                }
                other => panic!("expected StartTimer, got {:?}", other),
            },
            other => panic!("expected Dispatched, got: {}", outcome_kind(&other)),
        }
    }

    #[test]
    fn asr_failure_with_gemma_audio_falls_through_audio() {
        let err = AsrClientError::Timeout { timeout_ms: 500 };
        let outcome = outcome_for_asr_error(AsrFallback::GemmaAudio, &err);
        assert!(matches!(outcome, AsrOutcome::FallThroughAudio(None)));
    }

    #[test]
    fn asr_failure_with_gemma_text_emits_placeholder_text() {
        let err = AsrClientError::Unavailable {
            url: "http://127.0.0.1:8645".to_string(),
            message: "connection refused".to_string(),
        };
        let outcome = outcome_for_asr_error(AsrFallback::GemmaText, &err);
        match outcome {
            AsrOutcome::FallThroughText(t) => {
                assert!(t.contains("transcription unavailable"));
            }
            other => panic!("expected FallThroughText, got: {}", outcome_kind(&other)),
        }
    }

    #[test]
    fn asr_failure_with_error_fallback_serves_5xx() {
        let err = AsrClientError::Timeout { timeout_ms: 500 };
        let outcome = outcome_for_asr_error(AsrFallback::Error, &err);
        match outcome {
            AsrOutcome::ServeError(resp) => {
                assert!(resp.status().is_server_error());
            }
            other => panic!("expected ServeError, got: {}", outcome_kind(&other)),
        }
    }

    fn outcome_kind(o: &AsrOutcome) -> &'static str {
        match o {
            AsrOutcome::Dispatched(_, _) => "Dispatched",
            AsrOutcome::FallThroughAudio(_) => "FallThroughAudio",
            AsrOutcome::FallThroughText(_) => "FallThroughText",
            AsrOutcome::ServeError(_) => "ServeError",
        }
    }

    // Suppress unused-variable warning on `cmd` type if Command import shifts.
    #[allow(dead_code)]
    fn _command_marker(_c: Command) {}
}

async fn post_voice_warmup(
    State(_state): State<Arc<ServerState>>,
) -> Result<impl IntoResponse, AppError> {
    let voice_cfg = VoiceConfig::default();
    let started = std::time::Instant::now();
    radiobox_voice::ollama::warmup(&voice_cfg)
        .await
        .map_err(|err| map_voice_error(err, None))?;
    Ok(ok(
        None,
        json!({
            "warmed": true,
            "duration_ms": started.elapsed().as_millis(),
        }),
    ))
}

async fn post_listening_start(
    State(state): State<Arc<ServerState>>,
) -> Result<impl IntoResponse, AppError> {
    let envelope = resolve::pause(state.config.as_ref())
        .await
        .map_err(|err| map_resolve_error("listening_start", err))?;
    let paused = envelope.state == "paused";
    Ok(ok(
        Some("listening_start"),
        json!({
            "paused": paused,
            "state": envelope.state,
            "title": envelope.title,
        }),
    ))
}

/// Should the orchestrator attempt an implicit unpause after executing a resolved command?
///
/// /listening/start always pauses mpv at wake-word time; the implicit
/// unpause AFTER the dispatch is what resumes the radio for commands
/// that don't manage playback state themselves.
///
/// Returns FALSE only for commands that already own the resulting mpv
/// state — they would conflict with an unpause:
/// - LiveStation / Audio: starts new content (replaces current playback)
/// - Playback Stop/Pause/Resume: explicit playback control by the user
/// - AddToShoppingList: pre-existing — shopping-list adds don't expect
///   the radio to resume (kept for backwards compatibility; revisit if
///   it surfaces as a bug)
/// - StopEverything: panic verb deliberately stops the radio
///
/// Timer commands (set/cancel/pause/resume/extend/query) leave mpv state
/// untouched and SHOULD resume the radio paused by /listening/start —
/// the wake-word-pause + chime-fire-duck-restore chain only works if mpv
/// is actually playing when the chime fires.
pub(crate) fn should_unpause_after(playable: &ResolvedPlayable) -> bool {
    use radiobox_voice::PlaybackAction;
    !matches!(
        playable,
        ResolvedPlayable::LiveStation(_)
            | ResolvedPlayable::Audio(_)
            | ResolvedPlayable::Playback(PlaybackAction::Stop)
            | ResolvedPlayable::Playback(PlaybackAction::Pause)
            | ResolvedPlayable::Playback(PlaybackAction::Resume)
            // Shopping-list adds don't touch playback at all; nothing to unpause.
            | ResolvedPlayable::AddToShoppingList(_)
            // Panic verb deliberately stops radio; no implicit unpause.
            | ResolvedPlayable::StopEverything
    )
}

/// Process a resolved command (from voice intent) and return the `/listen` response.
/// This is the seam extracted from `post_listen` so implicit-unpause logic can be
/// tested without requiring a real Ollama or audio WAV.
pub(crate) async fn process_resolved_listen(
    state: &Arc<ServerState>,
    resolved: ResolvedCommand,
) -> Response {
    // voice-timers §4.6 (chime context override, Decision 4): while a
    // chime is firing, treat `playback_control(stop)` as silence-chime
    // so the user's "stop" silences the alarm rather than the radio.
    // Outside chime context, bare `stop` keeps its today behaviour.
    if state.chime.is_active()
        && matches!(
            resolved.playable,
            ResolvedPlayable::Playback(radiobox_voice::PlaybackAction::Stop)
        )
    {
        state.chime.silence().await;
        return ok(
            Some("silence_chime"),
            serde_json::json!({
                "command": "silence_chime",
                "heard_text": resolved.heard_text,
            }),
        )
        .into_response();
    }

    let tool = resolved_tool_name(&resolved);
    let result = execute_voice_resolved_command(state, &resolved).await;

    if should_unpause_after(&resolved.playable) {
        attempt_implicit_unpause(state).await;
    }

    match result {
        Ok(mut result) => {
            // voice-timers §5.5 — timer responses with no canned WAV
            // (unusual durations, query_timer) carry a `tts_fallback_phrase`
            // for live Piper synthesis. Inert no-op for non-timer responses.
            maybe_speak_tts_fallback(state, &mut result).await;
            ok(Some(tool), result).into_response()
        }
        Err(error) => {
            voice_error_response_with_policy(
                state,
                error.source,
                error.confirmation_tts,
                error.error_tts,
                error.speak_error_on_failure,
            )
            .await
        }
    }
}

async fn attempt_implicit_unpause(state: &Arc<ServerState>) {
    if let Err(err) = resolve::unpause(state.config.as_ref()).await {
        tracing::warn!(error = %err, "implicit unpause failed; audio may remain paused");
    }
}

/// Speak the result's `tts_fallback_phrase` via Piper when no canned
/// WAV was emitted. voice-timers §5.5: timer commands at unusual
/// durations (e.g. 47-min) and `query_timer` ("4 minutes 5 seconds
/// remaining") fall back to live Piper synthesis. Mutates `result` to
/// attach the TTS diagnostic.
async fn maybe_speak_tts_fallback(state: &Arc<ServerState>, result: &mut Value) {
    let canned = result.get("canned_ack");
    let phrase = result.get("tts_fallback_phrase").and_then(Value::as_str);
    let needs_piper = matches!(canned, Some(Value::Null) | None) && phrase.is_some();
    if !needs_piper {
        return;
    }
    let text = phrase.unwrap().to_string();
    let tts = speak_confirm(state, &text).await;
    attach_tts_diagnostic(result, tts);
}

// Early `/listen` failures still need to release any prior `/listening/start` pause.
async fn finalize_listen_error(
    state: &Arc<ServerState>,
    error: AppError,
    confirmation_tts: Option<TtsDiagnostic>,
    existing_error_tts: Option<TtsDiagnostic>,
    should_speak_error_tts: bool,
) -> Response {
    let response = voice_error_response_with_policy(
        state,
        error,
        confirmation_tts,
        existing_error_tts,
        should_speak_error_tts,
    )
    .await;
    attempt_implicit_unpause(state).await;
    response
}

fn suppress_wakeword_no_toolcall_error_tts(source: &str, err: &anyhow::Error) -> bool {
    source == "wakeword"
        && err
            .downcast_ref::<VoiceError>()
            .is_some_and(|voice_error| matches!(voice_error, VoiceError::NoToolCall { .. }))
}

async fn execute_resolve_and_play(
    state: &Arc<ServerState>,
    tool: &str,
    content_type: ContentType,
    name: &str,
    heard_text: Option<String>,
) -> Result<Value, AppError> {
    if content_type == ContentType::Audio && crate::on_demand::ranking_enabled() {
        return crate::on_demand::execute(state, tool, name, heard_text).await;
    }

    let envelope = resolve::play(state.config.as_ref(), content_type.clone(), name)
        .await
        .map_err(|err| map_resolve_error(tool, err))?;

    record_playback_envelope(state, tool, &envelope).await;

    Ok(json!({
        "heard_text": heard_text,
        "title": envelope.title,
        "tier": envelope.tier,
        "source": envelope.source,
        "state": envelope.state,
        "station_id": (content_type == ContentType::LiveRadio).then_some(name),
        "programme": (content_type == ContentType::Audio).then_some(name),
    }))
}

#[derive(Debug)]
struct VoiceExecutionError {
    source: AppError,
    confirmation_tts: Option<TtsDiagnostic>,
    error_tts: Option<TtsDiagnostic>,
    /// Whether to speak an error utterance on failure. Stop is silent on failure.
    speak_error_on_failure: bool,
}

async fn execute_voice_resolved_command(
    state: &Arc<ServerState>,
    resolved: &ResolvedCommand,
) -> Result<Value, VoiceExecutionError> {
    match &resolved.playable {
        ResolvedPlayable::LiveStation(id) => {
            execute_voice_play(
                state,
                "play_live_radio",
                ContentType::LiveRadio,
                id,
                Some(resolved.heard_text.clone()),
                play_confirmation_text(&resolved.playable),
            )
            .await
        }
        ResolvedPlayable::Audio(name) => {
            execute_voice_play_deferred(
                state,
                "play_audio",
                ContentType::Audio,
                name,
                Some(resolved.heard_text.clone()),
                play_confirmation_text(&resolved.playable),
            )
            .await
        }
        ResolvedPlayable::Search(query) => {
            execute_voice_post_action(
                state,
                resolved,
                format!("I found BBC Sounds results for {query}"),
                true,
            )
            .await
        }
        ResolvedPlayable::Playback(action) => {
            let is_stop = matches!(action, radiobox_voice::PlaybackAction::Stop);
            let confirmation = match action {
                radiobox_voice::PlaybackAction::Pause => "Paused".to_string(),
                radiobox_voice::PlaybackAction::Stop => "Stopped".to_string(),
                radiobox_voice::PlaybackAction::Resume => "Resumed playback".to_string(),
                other => format!(
                    "Playback control {} is not supported yet",
                    playback_action_label(*other)
                ),
            };
            execute_voice_post_action(state, resolved, confirmation, !is_stop).await
        }
        ResolvedPlayable::NowPlaying => {
            let mut result = execute_resolved_command(state, resolved)
                .await
                .map_err(|source| VoiceExecutionError {
                    source,
                    confirmation_tts: None,
                    error_tts: None,
                    speak_error_on_failure: true,
                })?;
            let confirmation = now_playing_confirmation_text(&result);
            let tts = speak_confirm(state, &confirmation).await;
            attach_tts_diagnostic(&mut result, tts);
            Ok(result)
        }
        ResolvedPlayable::AddToShoppingList(raw_item) => {
            // Deferred speech (D4): only speak success once the bridge has
            // acknowledged. On failure, speak the kind-specific error.
            match execute_add_to_shopping_list(state, raw_item).await {
                Ok(mut result) => {
                    let item = result
                        .get("item")
                        .and_then(Value::as_str)
                        .unwrap_or(raw_item.as_str());
                    let confirmation = format!("added {item}");
                    let tts = speak_confirm(state, &confirmation).await;
                    attach_tts_diagnostic(&mut result, tts);
                    Ok(result)
                }
                Err(source) => {
                    let error_tts =
                        speak_error(state, spoken_error_message(&source)).await;
                    Err(VoiceExecutionError {
                        source,
                        confirmation_tts: None,
                        error_tts,
                        speak_error_on_failure: true,
                    })
                }
            }
        }
        // ---- voice-timers (Decision 1, revised) — atomic timer arms ----
        // §8.2 — emergency disable: if RADIOBOX_TIMERS_ENABLED=false,
        // every timer tool short-circuits to a structured response and
        // never touches TimerService / chime / resolver. Single check
        // covers all seven arms.
        ResolvedPlayable::StartTimer { .. }
        | ResolvedPlayable::CancelTimer
        | ResolvedPlayable::PauseTimer
        | ResolvedPlayable::ResumeTimer
        | ResolvedPlayable::ExtendTimer { .. }
        | ResolvedPlayable::QueryTimer
        | ResolvedPlayable::StopEverything
            if !state.config.timers_enabled =>
        {
            Ok(serde_json::json!({
                "command": resolved_tool_name(resolved),
                "state": "feature_disabled",
                "reason": "RADIOBOX_TIMERS_ENABLED=false on this host",
            }))
        }
        ResolvedPlayable::StartTimer { duration_secs } => {
            Ok(execute_start_timer(state, *duration_secs))
        }
        ResolvedPlayable::CancelTimer => Ok(execute_cancel_timer(state).await),
        ResolvedPlayable::PauseTimer => Ok(execute_pause_timer(state)),
        ResolvedPlayable::ResumeTimer => Ok(execute_resume_timer(state)),
        ResolvedPlayable::ExtendTimer { delta_secs } => {
            Ok(execute_extend_timer(state, *delta_secs))
        }
        ResolvedPlayable::QueryTimer => Ok(execute_query_timer(state)),
        ResolvedPlayable::StopEverything => Ok(execute_stop_everything(state).await),
    }
}

// ---- voice-timers — TimerService dispatch helpers -----------------------

fn execute_start_timer(state: &Arc<ServerState>, duration_secs: u64) -> Value {
    let dur = std::time::Duration::from_secs(duration_secs);
    let timer = state.timer_service.set(dur);
    let ack = crate::timer::ack_for_set(dur);
    serde_json::json!({
        "command": "start_timer",
        "timer_id": timer.id.to_string(),
        "duration_secs": duration_secs,
        "canned_ack": ack.canned,
        "tts_fallback_phrase": ack.fallback_phrase,
    })
}

async fn execute_cancel_timer(state: &Arc<ServerState>) -> Value {
    let prev = state.timer_service.cancel();
    // If the chime is firing, "cancel timer" / "stop timer" should
    // silence the alarm too — the user's intent is "I'm done with this
    // timer", which clearly includes the audible alert. The chime task's
    // restore step (in chime.rs::run_fire_sequence) will un-duck the
    // radio after silence.
    let silenced_chime = state.chime.is_active();
    if silenced_chime {
        state.chime.silence().await;
    }
    let (canned, st) = match &prev {
        Some(_) => ("timer-cancelled.wav", "cancelled"),
        None if silenced_chime => ("timer-cancelled.wav", "chime_silenced"),
        None => ("no-timer-running.wav", "no_timer"),
    };
    serde_json::json!({
        "command": "cancel_timer",
        "state": st,
        "canned_ack": canned,
        "had_timer": prev.is_some(),
        "silenced_chime": silenced_chime,
    })
}

fn execute_pause_timer(state: &Arc<ServerState>) -> Value {
    let snap = state.timer_service.pause();
    let (canned, st, had) = match &snap {
        Some(_) => ("timer-paused.wav", "paused", true),
        None => ("no-timer-running.wav", "no_timer", false),
    };
    serde_json::json!({
        "command": "pause_timer",
        "state": st,
        "canned_ack": canned,
        "had_timer": had,
    })
}

fn execute_resume_timer(state: &Arc<ServerState>) -> Value {
    let snap = state.timer_service.resume();
    let (canned, st, had) = match &snap {
        Some(_) => ("timer-resumed.wav", "running", true),
        None => ("no-timer-running.wav", "no_timer", false),
    };
    serde_json::json!({
        "command": "resume_timer",
        "state": st,
        "canned_ack": canned,
        "had_timer": had,
    })
}

fn execute_extend_timer(state: &Arc<ServerState>, delta_secs: u64) -> Value {
    let delta = std::time::Duration::from_secs(delta_secs);
    let snap = state.timer_service.extend(delta);
    match &snap {
        Some(t) => {
            let ack = crate::timer::ack_for_extend(delta);
            let st = if t.is_paused() { "paused" } else { "running" };
            serde_json::json!({
                "command": "extend_timer",
                "delta_secs": delta_secs,
                "state": st,
                "canned_ack": ack.canned,
                "tts_fallback_phrase": ack.fallback_phrase,
                "had_timer": true,
            })
        }
        None => serde_json::json!({
            "command": "extend_timer",
            "delta_secs": delta_secs,
            "state": "no_timer",
            "canned_ack": "no-timer-running.wav",
            "had_timer": false,
        }),
    }
}

fn execute_query_timer(state: &Arc<ServerState>) -> Value {
    match state.timer_service.snapshot() {
        Some(t) => {
            let now = chrono::Utc::now();
            let remaining = t.remaining(now).unwrap_or(std::time::Duration::ZERO);
            let ack = crate::timer::ack_for_query(remaining, t.is_paused());
            serde_json::json!({
                "command": "query_timer",
                "remaining_secs": remaining.as_secs(),
                "paused": t.is_paused(),
                "canned_ack": ack.canned,
                "tts_fallback_phrase": ack.fallback_phrase,
                "had_timer": true,
            })
        }
        None => serde_json::json!({
            "command": "query_timer",
            "state": "no_timer",
            "canned_ack": "no-timer-running.wav",
            "had_timer": false,
        }),
    }
}

/// voice-timers §4.7 — panic verb. Cancels timer + silences any active
/// chime + stops resolver playback. Side effects beyond TimerService
/// (chime, resolver) live here rather than in a pure helper because
/// they're inherently I/O-bound.
async fn execute_stop_everything(state: &Arc<ServerState>) -> Value {
    let prev = state.timer_service.cancel();
    if state.chime.is_active() {
        state.chime.silence().await;
    }
    if let Err(err) = resolve::stop(state.config.as_ref()).await {
        tracing::warn!(error = %err, "panic verb: resolver stop failed");
    }
    serde_json::json!({
        "command": "stop_everything",
        "cancelled_timer": prev.is_some(),
        "canned_ack": "stopped-everything.wav",
    })
}

/// Drive the confirmation TTS and the resolver `/play` arms concurrently via
/// `tokio::join!`. Both arms always run to completion: a confirmation failure
/// does not cancel the resolver, and a resolver failure does not cancel the
/// confirmation (its diagnostic is preserved on the resulting error).
pub(crate) async fn join_confirm_and_play<C, R>(
    confirm: C,
    resolve: R,
) -> Result<(Value, Option<TtsDiagnostic>), VoiceExecutionError>
where
    C: std::future::Future<Output = Option<TtsDiagnostic>>,
    R: std::future::Future<Output = Result<Value, AppError>>,
{
    let (confirmation_tts, resolve_result) = tokio::join!(confirm, resolve);
    match resolve_result {
        Ok(result) => Ok((result, confirmation_tts)),
        Err(source) => Err(VoiceExecutionError {
            source,
            confirmation_tts,
            error_tts: None,
            speak_error_on_failure: true,
        }),
    }
}

/// Optimistic play: confirmation TTS and resolver `/play` run concurrently.
/// Used for LiveStation and canonical Podcast where canonical IDs exist and
/// the confirmation phrase ("Playing Radio 4.") cannot be wrong.
async fn execute_voice_play(
    state: &Arc<ServerState>,
    tool: &str,
    content_type: ContentType,
    name: &str,
    heard_text: Option<String>,
    confirmation: String,
) -> Result<Value, VoiceExecutionError> {
    let (mut result, confirmation_tts) = join_confirm_and_play(
        speak_confirm(state, &confirmation),
        execute_resolve_and_play(state, tool, content_type, name, heard_text),
    )
    .await?;
    attach_tts_diagnostic(&mut result, confirmation_tts);
    Ok(result)
}

/// Deferred play for Programme(_): invoke resolver /play first, speak confirmation
/// only if playback succeeds. On failure, speak error message.
async fn execute_voice_play_deferred(
    state: &Arc<ServerState>,
    tool: &str,
    content_type: ContentType,
    name: &str,
    heard_text: Option<String>,
    confirmation: String,
) -> Result<Value, VoiceExecutionError> {
    match execute_resolve_and_play(state, tool, content_type, name, heard_text).await {
        Ok(mut result) => {
            let confirmation_tts = speak_confirm(state, &confirmation).await;
            attach_tts_diagnostic(&mut result, confirmation_tts);
            Ok(result)
        }
        Err(source) => {
            let error_tts = speak_error(state, spoken_error_message(&source)).await;
            Err(VoiceExecutionError {
                source,
                confirmation_tts: None,
                error_tts,
                speak_error_on_failure: true,
            })
        }
    }
}

async fn execute_voice_post_action(
    state: &Arc<ServerState>,
    resolved: &ResolvedCommand,
    confirmation: String,
    speak_error_on_failure: bool,
) -> Result<Value, VoiceExecutionError> {
    // Same structured-concurrency rationale as `execute_voice_play`: the
    // confirmation phrase ("Stopped", "Paused", "Resumed playback") is fixed
    // and cannot be wrong, so we run it concurrently with the resolver call.
    let (resolved_result, confirmation_tts) = tokio::join!(
        execute_resolved_command(state, resolved),
        speak_confirm(state, &confirmation),
    );
    match resolved_result {
        Ok(mut result) => {
            attach_tts_diagnostic(&mut result, confirmation_tts);
            Ok(result)
        }
        Err(source) => Err(VoiceExecutionError {
            source,
            confirmation_tts,
            error_tts: None,
            speak_error_on_failure,
        }),
    }
}

async fn execute_resolved_command(
    state: &Arc<ServerState>,
    resolved: &ResolvedCommand,
) -> Result<Value, AppError> {
    match &resolved.playable {
        ResolvedPlayable::LiveStation(id) => {
            execute_resolve_and_play(
                state,
                "play_live_radio",
                ContentType::LiveRadio,
                id,
                Some(resolved.heard_text.clone()),
            )
            .await
        }
        ResolvedPlayable::Audio(name) => {
            execute_resolve_and_play(
                state,
                "play_audio",
                ContentType::Audio,
                name,
                Some(resolved.heard_text.clone()),
            )
            .await
        }
        ResolvedPlayable::Search(query) => {
            let snapshot = resolve::search(state.config.as_ref(), query)
                .await
                .map_err(|err| {
                    map_resolver_error(Some("search_bbc_sounds".to_string()), err.to_string())
                })?;
            Ok(json!({
                "heard_text": resolved.heard_text,
                "query": query,
                "results": snapshot.lines().map(str::trim).filter(|line| !line.is_empty()).collect::<Vec<_>>(),
                "snapshot": snapshot,
            }))
        }
        ResolvedPlayable::Playback(action) => {
            let action_name = match action {
                radiobox_voice::PlaybackAction::Pause => "pause",
                radiobox_voice::PlaybackAction::Resume => "resume",
                radiobox_voice::PlaybackAction::Stop => "stop",
                radiobox_voice::PlaybackAction::VolumeUp => "volume_up",
                radiobox_voice::PlaybackAction::VolumeDown => "volume_down",
                radiobox_voice::PlaybackAction::Next => "next",
                radiobox_voice::PlaybackAction::Previous => "previous",
            };
            let action = match action {
                radiobox_voice::PlaybackAction::Pause => PlaybackControlRequestAction::Pause,
                radiobox_voice::PlaybackAction::Resume => PlaybackControlRequestAction::Resume,
                radiobox_voice::PlaybackAction::Stop => PlaybackControlRequestAction::Stop,
                other => {
                    return Err(AppError::PlaybackFailed {
                        tool: Some("playback_control".to_string()),
                        message: format!("unsupported playback_control action: {other:?}"),
                    })
                }
            };
            let result = execute_playback_control(state, action).await?;
            Ok(json!({
                "heard_text": resolved.heard_text,
                "action": action_name,
                "playback": result,
            }))
        }
        ResolvedPlayable::NowPlaying => {
            let envelope: Value = resolve::playback_state(state.config.as_ref())
                .await
                .map_err(|err| {
                    map_resolver_error(Some("now_playing".to_string()), err.to_string())
                })?;
            let mut current = state.last_playback.read().await.clone();
            if let Some(s) = envelope.get("state").and_then(Value::as_str) {
                current.state = s.to_string();
            }
            if let Some(t) = envelope.get("title").and_then(Value::as_str) {
                current.title = Some(t.to_string());
            }
            if let Some(src) = envelope.get("source").and_then(Value::as_str) {
                current.source = Some(src.to_string());
            }
            if let Some(tier) = envelope.get("tier").and_then(Value::as_str) {
                current.tier = Some(tier.to_string());
            }
            current.media_time = envelope.get("position_s").and_then(Value::as_f64);
            current.duration = envelope.get("duration_s").and_then(Value::as_f64);
            Ok(serde_json::to_value(current.clone()).expect("now playing state should serialize"))
        }
        ResolvedPlayable::AddToShoppingList(item) => {
            execute_add_to_shopping_list(state, item).await
        }
        // voice-timers — these arms are unreachable here because all
        // timer paths go through `execute_voice_resolved_command` which
        // dispatches them BEFORE delegating to `execute_resolved_command`.
        // We pattern-match exhaustively to keep adding a new variant from
        // silently slipping into the wrong path.
        ResolvedPlayable::StartTimer { .. }
        | ResolvedPlayable::CancelTimer
        | ResolvedPlayable::PauseTimer
        | ResolvedPlayable::ResumeTimer
        | ResolvedPlayable::ExtendTimer { .. }
        | ResolvedPlayable::QueryTimer
        | ResolvedPlayable::StopEverything => Err(AppError::Internal {
            tool: Some(resolved_tool_name(resolved).to_string()),
            message: "timer commands must dispatch via execute_voice_resolved_command, \
                      not execute_resolved_command".to_string(),
        }),
    }
}

async fn execute_playback_control(
    state: &Arc<ServerState>,
    action: PlaybackControlRequestAction,
) -> Result<Value, AppError> {
    let envelope = match action {
        PlaybackControlRequestAction::Pause => resolve::pause(state.config.as_ref())
            .await
            .map_err(|err| map_resolve_error("playback_control", err))?,
        PlaybackControlRequestAction::Stop => resolve::stop(state.config.as_ref())
            .await
            .map_err(|err| map_resolve_error("playback_control", err))?,
        PlaybackControlRequestAction::Resume => {
            let last = state.last_playback.read().await.clone();
            if let Some(title) = last.title.as_deref() {
                let name = title;
                let content_type = match last.tier.as_deref() {
                    Some("tier1") | Some("tier3") => ContentType::Audio,
                    _ => ContentType::LiveRadio,
                };
                resolve::play(state.config.as_ref(), content_type, name)
                    .await
                    .map_err(|err| map_resolve_error("playback_control", err))?
            } else {
                return Err(AppError::PlaybackFailed {
                    tool: Some("playback_control".to_string()),
                    message: "no previous playback to resume".to_string(),
                });
            }
        }
    };

    let mut current = state.last_playback.write().await;
    update_state_from_envelope(&mut current, &envelope);
    Ok(serde_json::to_value(envelope).expect("envelope should serialize"))
}

/// Normalize an item, validate the configured group JID is set, and POST to
/// the WhatsApp bridge. Returns the JSON `result` payload on success; maps
/// bridge errors per design.md D10.
async fn execute_add_to_shopping_list(
    state: &Arc<ServerState>,
    raw_item: &str,
) -> Result<Value, AppError> {
    let normalized = normalize_item(raw_item).ok_or_else(|| AppError::Validation {
        tool: Some("add_to_shopping_list".to_string()),
        message: "item is empty after normalization".to_string(),
    })?;

    let jid = state.config.shopping_list_group_jid.as_str();
    if jid.is_empty() {
        return Err(AppError::Validation {
            tool: Some("add_to_shopping_list".to_string()),
            message: "RADIOBOX_SHOPPING_LIST_GROUP_JID is not configured".to_string(),
        });
    }

    match state.whatsapp_client.send(jid, &normalized).await {
        Ok(send) => {
            tracing::info!(
                jid = %jid,
                item = %normalized,
                bridge_message = %send.bridge_message,
                "shopping-list item sent to WhatsApp",
            );
            Ok(json!({
                "item": normalized,
                "group_jid": jid,
                "wa_message_id": send.bridge_message,
                "tier": "wa_send",
            }))
        }
        Err(BridgeError::Unreachable(msg)) => Err(AppError::WhatsAppUnreachable {
            tool: Some("add_to_shopping_list".to_string()),
            message: msg,
        }),
        Err(BridgeError::SendFailed(msg)) => Err(AppError::WhatsAppSendFailed {
            tool: Some("add_to_shopping_list".to_string()),
            message: msg,
        }),
    }
}

pub(crate) async fn record_playback_envelope(
    state: &Arc<ServerState>,
    tool: &str,
    envelope: &PlaybackEnvelope,
) {
    let mut current = state.last_playback.write().await;
    current.state = envelope.state.clone();
    current.source = envelope.source.clone();
    current.tool = Some(tool.to_string());
    current.title = envelope.title.clone();
    current.tier = envelope.tier.clone();
    current.playback_target = None;
    current.media_time = envelope.position_s;
    current.duration = envelope.duration_s;
}

fn update_state_from_envelope(current: &mut NowPlayingState, envelope: &PlaybackEnvelope) {
    current.state = envelope.state.clone();
    current.media_time = envelope.position_s;
    current.duration = envelope.duration_s;
    current.source = envelope.source.clone().or_else(|| current.source.clone());
    current.title = envelope.title.clone().or_else(|| current.title.clone());
    current.tier = envelope.tier.clone();
}

/// Extract turn_id from `X-Radiobox-Turn` header, or generate a new one.
/// Returns `(turn_id, "inherited")` or `(new_uuid, "self")`.
pub(crate) fn extract_turn_id(headers: &HeaderMap) -> (Uuid, &'static str) {
    if let Some(val) = headers.get(TURN_ID_HEADER) {
        if let Ok(s) = val.to_str() {
            if let Ok(id) = s.parse::<Uuid>() {
                return (id, "inherited");
            }
        }
    }
    (Uuid::new_v4(), "self")
}

fn resolved_playable_kind(playable: &ResolvedPlayable) -> &'static str {
    match playable {
        ResolvedPlayable::LiveStation(_) => "live_radio",
        ResolvedPlayable::Audio(_) => "programme",
        ResolvedPlayable::Playback(_) => "stop",
        ResolvedPlayable::Search(_) => "search",
        ResolvedPlayable::NowPlaying => "now_playing",
        ResolvedPlayable::AddToShoppingList(_) => "shopping_list_add",
        ResolvedPlayable::StartTimer { .. } => "timer_set",
        ResolvedPlayable::CancelTimer => "timer_cancel",
        ResolvedPlayable::PauseTimer => "timer_pause",
        ResolvedPlayable::ResumeTimer => "timer_resume",
        ResolvedPlayable::ExtendTimer { .. } => "timer_extend",
        ResolvedPlayable::QueryTimer => "timer_query",
        ResolvedPlayable::StopEverything => "stop_everything",
    }
}

async fn speak_for_voice(state: &Arc<ServerState>, text: &str) -> Option<TtsDiagnostic> {
    let tts_client = state.tts_client.as_ref()?;
    Some(match tts_client.speak(text).await {
        Ok(response) => TtsDiagnostic::success(response),
        Err(error) => TtsDiagnostic::failure(error),
    })
}

/// If `text` matches a canned phrase id baked on the satellite, dispatch
/// playback there and return a diagnostic with `voice="canned"`. On 404/503
/// or transport error, log `tts.canned_fallback` and return None so the
/// caller can fall through to the Piper TTS path.
async fn try_canned_short_circuit(
    state: &Arc<ServerState>,
    text: &str,
) -> Option<TtsDiagnostic> {
    // Respect the global TTS disable flag — when TTS is off, neither Piper
    // nor the canned short-circuit may emit a diagnostic.
    state.tts_client.as_ref()?;
    let id = crate::canned_lookup::canned_id_for(text)?;
    match crate::satellite_client::play_canned(state.config.as_ref(), id).await {
        Ok(crate::satellite_client::PlayCannedOutcome::Dispatched { duration_ms }) => {
            Some(TtsDiagnostic {
                attempted: true,
                success: true,
                duration_ms: Some(duration_ms),
                audio_out: None,
                voice: Some("canned".to_string()),
                chars: None,
                error: None,
            })
        }
        Ok(crate::satellite_client::PlayCannedOutcome::NotAvailable { reason }) => {
            tracing::warn!(
                event = "tts.canned_fallback",
                id = id,
                reason = reason,
                "satellite canned WAV unavailable; falling back to Piper"
            );
            None
        }
        Err(err) => {
            tracing::warn!(
                event = "tts.canned_fallback",
                id = id,
                reason = "satellite_rpc_error",
                error = %err,
                "satellite RPC failed; falling back to Piper"
            );
            None
        }
    }
}

/// Speak `text` and emit an `orch.tts.confirm` span around the call.
///
/// Confirmation phrases that match a baked canned WAV (see [`canned_lookup`])
/// are dispatched satellite-side via `/play-canned/<id>` instead of going
/// through Piper. On 404/503/RPC failure the caller falls back to Piper —
/// the diagnostic shape is identical except `voice="canned"` for the
/// short-circuit path.
pub(crate) async fn speak_confirm(
    state: &Arc<ServerState>,
    text: &str,
) -> Option<TtsDiagnostic> {
    let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
    let span = SpanGuard::start("orchestrator", "orch.tts.confirm", turn_id);
    let result = match try_canned_short_circuit(state, text).await {
        Some(diag) => Some(diag),
        None => speak_for_voice(state, text).await,
    };
    span.end(result.as_ref().map_or(false, |d| d.success));
    result
}

/// Speak `text` and emit an `orch.tts.error` span around the call.
pub(crate) async fn speak_error(
    state: &Arc<ServerState>,
    text: &str,
) -> Option<TtsDiagnostic> {
    let turn_id = current_turn_id().unwrap_or_else(Uuid::new_v4);
    let span = SpanGuard::start("orchestrator", "orch.tts.error", turn_id);
    let result = speak_for_voice(state, text).await;
    span.end(result.as_ref().map_or(false, |d| d.success));
    result
}

fn attach_tts_diagnostic(result: &mut Value, tts: Option<TtsDiagnostic>) {
    let Some(tts) = tts else {
        return;
    };
    let diagnostic = serde_json::to_value(tts).expect("TTS diagnostic should serialize");
    match result {
        Value::Object(map) => {
            map.insert("tts".to_string(), diagnostic);
        }
        _ => {
            let value = std::mem::take(result);
            *result = json!({
                "value": value,
                "tts": diagnostic,
            });
        }
    }
}

fn attach_tts_attempts(result: &mut Value, attempts: TtsAttempts) {
    let diagnostic =
        serde_json::to_value(attempts).expect("TTS attempts diagnostic should serialize");
    match result {
        Value::Object(map) => {
            map.insert("tts_attempts".to_string(), diagnostic);
        }
        _ => {
            let value = std::mem::take(result);
            *result = json!({
                "value": value,
                "tts_attempts": diagnostic,
            });
        }
    }
}

/// Build an error response for voice-command failures.
///
/// Always attempts a safe spoken error message when TTS is enabled, even if
/// `confirmation_tts` indicates an earlier confirmation attempt already occurred.
/// This replaces the old behaviour where a prior confirmation diagnostic
/// suppressed the error utterance entirely.
///
/// When both confirmation and error speech are present, the response includes
/// an additive `tts_attempts` diagnostic while keeping `result.tts` as the
/// final TTS attempt for backward compatibility.
async fn voice_error_response(
    state: &Arc<ServerState>,
    error: AppError,
    confirmation_tts: Option<TtsDiagnostic>,
    existing_error_tts: Option<TtsDiagnostic>,
) -> Response {
    voice_error_response_with_policy(state, error, confirmation_tts, existing_error_tts, true)
        .await
}

async fn voice_error_response_with_policy(
    state: &Arc<ServerState>,
    error: AppError,
    confirmation_tts: Option<TtsDiagnostic>,
    existing_error_tts: Option<TtsDiagnostic>,
    should_speak_error_tts: bool,
) -> Response {
    let error_tts = match existing_error_tts {
        Some(tts) => Some(tts),
        None if should_speak_error_tts => {
            speak_error(state, spoken_error_message(&error)).await
        }
        None => None,
    };

    let has_both = confirmation_tts.is_some() && error_tts.is_some();
    let result = if confirmation_tts.is_some() || error_tts.is_some() {
        let mut map = serde_json::Map::new();

        // Always include tts as the last-attempt diagnostic for backward compatibility
        if let Some(ref tts) = error_tts {
            map.insert(
                "tts".to_string(),
                serde_json::to_value(tts).expect("tts diagnostic should serialize"),
            );
        } else if let Some(ref tts) = confirmation_tts {
            map.insert(
                "tts".to_string(),
                serde_json::to_value(tts).expect("tts diagnostic should serialize"),
            );
        }

        // Add tts_attempts when both confirmation and error speech occurred
        if has_both {
            let attempts = TtsAttempts {
                confirmation: confirmation_tts,
                error: error_tts,
            };
            map.insert(
                "tts_attempts".to_string(),
                serde_json::to_value(attempts).expect("tts_attempts should serialize"),
            );
        }

        Some(Value::Object(map))
    } else {
        None
    };

    let status = error.status();
    let body = Envelope::<Value> {
        ok: false,
        tool: error.tool(),
        result,
        error: Some(ErrorBody {
            kind: error.kind().to_string(),
            message: error.message().to_string(),
        }),
    };
    (status, Json(body)).into_response()
}

fn play_confirmation_text(playable: &ResolvedPlayable) -> String {
    match playable {
        ResolvedPlayable::LiveStation(id) => format!("Playing {}", station_label(id)),
        ResolvedPlayable::Audio(name) => format!("Playing {name}"),
        _ => "Playing".to_string(),
    }
}

fn now_playing_confirmation_text(result: &Value) -> String {
    if let Some(title) = result
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.is_empty())
    {
        return format!("Now playing {title}");
    }
    if let Some(state) = result
        .get("state")
        .and_then(Value::as_str)
        .filter(|state| !state.is_empty())
    {
        return format!("Playback is {state}");
    }
    "Here is the current playback state".to_string()
}

fn spoken_error_message(error: &AppError) -> &'static str {
    let is_shopping_list = matches!(
        error.tool().as_deref(),
        Some("add_to_shopping_list")
    );
    match error {
        AppError::Validation { .. } if is_shopping_list => "I didn't catch what to add.",
        AppError::Validation { .. } => "Sorry, I could not use that request.",
        AppError::UnknownEntity { .. } => "Sorry, I could not find that BBC audio.",
        AppError::ResolverUnreachable { .. } => "Sorry, I cannot reach playback right now.",
        AppError::OllamaUnreachable { .. } => "Sorry, I cannot understand speech right now.",
        AppError::ResolveFailed { .. } => "Sorry, I could not resolve that BBC audio.",
        AppError::PlaybackFailed { .. } => "Sorry, I could not control playback.",
        AppError::Internal { .. } => "Sorry, something went wrong.",
        AppError::WhatsAppUnreachable { .. } => "I couldn't reach WhatsApp, please try again.",
        AppError::WhatsAppSendFailed { .. } => "WhatsApp didn't accept that, please try again.",
    }
}

fn station_label(id: &str) -> &'static str {
    match id {
        "bbc_radio_one" => "BBC Radio 1",
        "bbc_radio_two" => "BBC Radio 2",
        "bbc_radio_three" => "BBC Radio 3",
        "bbc_radio_fourfm" => "BBC Radio 4",
        "bbc_radio_four_extra" => "BBC Radio 4 Extra",
        "bbc_radio_five_live" => "BBC Radio 5 Live",
        "bbc_6music" => "BBC 6 Music",
        "bbc_asian_network" => "BBC Asian Network",
        "bbc_world_service" => "BBC World Service",
        "bbc_1xtra" => "BBC Radio 1Xtra",
        _ => "BBC radio",
    }
}

fn playback_action_label(action: radiobox_voice::PlaybackAction) -> &'static str {
    match action {
        radiobox_voice::PlaybackAction::Pause => "pause",
        radiobox_voice::PlaybackAction::Resume => "resume",
        radiobox_voice::PlaybackAction::Stop => "stop",
        radiobox_voice::PlaybackAction::VolumeUp => "volume up",
        radiobox_voice::PlaybackAction::VolumeDown => "volume down",
        radiobox_voice::PlaybackAction::Next => "next",
        radiobox_voice::PlaybackAction::Previous => "previous",
    }
}

fn map_voice_error(err: anyhow::Error, tool: Option<String>) -> AppError {
    if let Some(voice_error) = err.downcast_ref::<VoiceError>() {
        return match voice_error {
            VoiceError::OllamaUnreachable { .. } => AppError::OllamaUnreachable {
                tool,
                message: voice_error.to_string(),
            },
            VoiceError::UnresolvedEntity {
                tool: voice_tool, ..
            } => AppError::UnknownEntity {
                tool: tool.unwrap_or_else(|| voice_tool.to_string()),
                message: voice_error.to_string(),
            },
            _ => AppError::Internal {
                tool,
                message: voice_error.to_string(),
            },
        };
    }

    AppError::Internal {
        tool,
        message: err.to_string(),
    }
}

pub(crate) fn map_resolve_error(tool: &str, error: crate::resolve::ResolverError) -> AppError {
    use crate::resolve::ResolverError;
    match error {
        ResolverError::UnknownEntity(message) => AppError::UnknownEntity {
            tool: tool.to_string(),
            message,
        },
        ResolverError::ResolverUnreachable(message)
        | ResolverError::VpnUnavailable(message)
        | ResolverError::BrowserUnavailable(message) => AppError::ResolverUnreachable {
            tool: Some(tool.to_string()),
            message,
        },
        ResolverError::TierExhausted { message, tried } => AppError::ResolveFailed {
            tool: Some(tool.to_string()),
            message: if tried.is_empty() {
                message
            } else {
                format!("{message} (tried: {})", tried.join(", "))
            },
        },
        ResolverError::UpstreamBad(message) => AppError::ResolveFailed {
            tool: Some(tool.to_string()),
            message,
        },
        ResolverError::Validation(message) => AppError::Validation {
            tool: Some(tool.to_string()),
            message,
        },
    }
}

fn map_resolver_error(tool: Option<String>, message: String) -> AppError {
    if looks_unreachable(&message) {
        return AppError::ResolverUnreachable { tool, message };
    }
    AppError::ResolveFailed { tool, message }
}

fn looks_unreachable(message: &str) -> bool {
    [
        "Connection refused",
        "dns error",
        "tcp connect error",
        "operation timed out",
        "error sending request",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}

fn resolved_tool_name(resolved: &ResolvedCommand) -> &'static str {
    match &resolved.playable {
        ResolvedPlayable::LiveStation(_) => "play_live_radio",
        ResolvedPlayable::Audio(_) => "play_audio",
        ResolvedPlayable::Search(_) => "search_bbc_sounds",
        ResolvedPlayable::Playback(_) => "playback_control",
        ResolvedPlayable::NowPlaying => "now_playing",
        ResolvedPlayable::AddToShoppingList(_) => "add_to_shopping_list",
        ResolvedPlayable::StartTimer { .. } => "start_timer",
        ResolvedPlayable::CancelTimer => "cancel_timer",
        ResolvedPlayable::PauseTimer => "pause_timer",
        ResolvedPlayable::ResumeTimer => "resume_timer",
        ResolvedPlayable::ExtendTimer { .. } => "extend_timer",
        ResolvedPlayable::QueryTimer => "query_timer",
        ResolvedPlayable::StopEverything => "stop_everything",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::json;
    use std::sync::{Arc, Mutex, OnceLock};
    use tower::util::ServiceExt;

    use crate::config::Config;

    struct TestServer {
        base_url: String,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn spawn_server(router: Router) -> TestServer {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind listener");
        let addr = listener.local_addr().expect("listener addr");
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.expect("serve router");
        });

        TestServer {
            base_url: format!("http://{}", addr),
            task,
        }
    }

    async fn spawn_prose_ollama_stub() -> TestServer {
        let router = Router::new()
            .route(
                "/api/tags",
                get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
            )
            .route(
                "/v1/chat/completions",
                post(|| async {
                    Json(json!({
                        "choices": [
                            {
                                "message": {
                                    "role": "assistant",
                                    "content": "Sorry, I didn\'t understand that."
                                }
                            }
                        ]
                    }))
                }),
            );

        spawn_server(router).await
    }

    /// Ollama stub that always returns a `now_playing` tool call with
    /// the configured `heard_text`. Useful for /listen pre-parser tests
    /// (voice-timers §3 / Option D): we can simulate any ASR transcript
    /// without needing a real Gemma. The `now_playing` tool is chosen
    /// because it has no entity fields to resolve — the `tools::tool_call_to_command`
    /// path is happy with just `heard_text`.
    async fn spawn_ollama_with_heard_text(heard_text: &'static str) -> TestServer {
        let router = Router::new()
            .route(
                "/api/tags",
                get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
            )
            .route(
                "/v1/chat/completions",
                post(move || async move {
                    let args = json!({ "heard_text": heard_text }).to_string();
                    Json(json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "tool_calls": [{
                                    "id": "call_1",
                                    "type": "function",
                                    "function": {
                                        "name": "now_playing",
                                        "arguments": args,
                                    }
                                }]
                            }
                        }]
                    }))
                }),
            );
        spawn_server(router).await
    }

    async fn spawn_unpause_tracking_resolver() -> (TestServer, Arc<Mutex<Vec<String>>>) {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let tracked = requests.clone();

        let router = Router::new()
            .route(
                "/health",
                get(|| async { (StatusCode::OK, Json(json!({ "ok": true }))) }),
            )
            .route(
                "/unpause",
                post(move || {
                    let tracked = tracked.clone();
                    async move {
                        tracked
                            .lock()
                            .expect("unpause tracker lock")
                            .push("unpause".to_string());
                        (StatusCode::OK, Json(json!({ "state": "playing" })))
                    }
                }),
            );

        (spawn_server(router).await, requests)
    }

    fn env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    /// Acquire the env_lock, recovering transparently from a prior
    /// test's panic. Without this every test downstream of a single
    /// panicked one would PoisonError-cascade — an unhelpful failure
    /// mode given the lock guards a process-global env var, not state
    /// the current test owns.
    fn env_guard() -> std::sync::MutexGuard<'static, ()> {
        env_lock().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn test_config() -> Config {
        Config {
            http_listen: "127.0.0.1:0".to_string(),
            resolver_url: "http://127.0.0.1:9".to_string(),
            socks_proxy: None,
            vm_ssh: None,
            dry_run: true,
            tts_url: "http://127.0.0.1:8091".to_string(),
            tts_enabled: false,
            tts_timeout_secs: 10,
            whatsapp_bridge_url: "http://127.0.0.1:8092".to_string(),
            shopping_list_group_jid: String::new(),
            timer_state_path: std::env::temp_dir()
                .join(format!("radiobox-test-timer-{}.json", uuid::Uuid::new_v4())),
            satellite_url: "http://127.0.0.1:1".to_string(),
            chime_file: "timer-fire.wav".to_string(),
            timers_enabled: true,
            asr_enabled: false,
            asr_url: "http://127.0.0.1:8645".to_string(),
            asr_timeout_ms: 500,
            asr_fallback: AsrFallback::GemmaAudio,
            activations_enabled: false,
            activations_dir: std::env::temp_dir()
                .join(format!("radiobox-test-activations-{}", uuid::Uuid::new_v4())),
            activations_cap: 100,
            activations_max_wav_bytes: 400_000,
        }
    }

    fn multipart_listen_request(
        boundary: &str,
        wav: &str,
        source: Option<&str>,
        capture_ms: Option<&str>,
        wake_confidence: Option<&str>,
        wake_model: Option<&str>,
    ) -> Request<Body> {
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\n{wav}\r\n"
        );
        if let Some(source) = source {
            body.push_str(&format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"source\"\r\n\r\n{source}\r\n"
            ));
        }
        if let Some(capture_ms) = capture_ms {
            body.push_str(&format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"capture_ms\"\r\n\r\n{capture_ms}\r\n"
            ));
        }
        if let Some(wake_confidence) = wake_confidence {
            body.push_str(&format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"wake_confidence\"\r\n\r\n{wake_confidence}\r\n"
            ));
        }
        if let Some(wake_model) = wake_model {
            body.push_str(&format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"wake_model\"\r\n\r\n{wake_model}\r\n"
            ));
        }
        body.push_str(&format!("--{boundary}--\r\n"));

        Request::builder()
            .method("POST")
            .uri("/listen")
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .expect("listen request")
    }

    #[tokio::test]
    async fn get_tool_schemas_returns_contract_names() {
        let app = router(ServerState::new(test_config()).expect("server state"));

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/mcp/tools")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::OK);

        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body bytes");
        let tools: Vec<Value> = serde_json::from_slice(&body).expect("tool schema JSON");
        let names: Vec<_> = tools
            .into_iter()
            .map(|tool| tool["function"]["name"].as_str().unwrap().to_string())
            .collect();

        assert_eq!(
            names,
            vec![
                "play_live_radio",
                "play_audio",
                "search_bbc_sounds",
                "playback_control",
                "now_playing",
                "add_to_shopping_list",
                "start_timer",
                "cancel_timer",
                "pause_timer",
                "resume_timer",
                "extend_timer",
                "query_timer",
                "stop_everything",
            ]
        );
    }

    #[tokio::test]
    async fn listen_returns_503_when_ollama_is_unreachable_and_health_stays_200() {
        let _guard = env_guard();
        let previous = std::env::var("OLLAMA_BASE_URL").ok();
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

        let app = router(ServerState::new(test_config()).expect("server state"));

        let listen_response = app
            .clone()
            .oneshot(multipart_listen_request(
                "radiobox-boundary-1",
                "RIFFfakeWAVE",
                None,
                None,
                None,
                None,
            ))
            .await
            .expect("listen response");

        assert_eq!(listen_response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let listen_body = to_bytes(listen_response.into_body(), usize::MAX)
            .await
            .expect("listen body bytes");
        let listen_json: Value = serde_json::from_slice(&listen_body).expect("listen JSON");
        assert_eq!(listen_json["ok"], Value::Bool(false));
        assert_eq!(
            listen_json["error"]["kind"],
            Value::String("ollama_unreachable".to_string())
        );

        let health_response = app
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .expect("health request"),
            )
            .await
            .expect("health response");

        assert_eq!(health_response.status(), StatusCode::OK);
        let health_body = to_bytes(health_response.into_body(), usize::MAX)
            .await
            .expect("health body bytes");
        let health_json: Value = serde_json::from_slice(&health_body).expect("health JSON");
        assert_eq!(health_json["orchestrator"]["running"], Value::Bool(true));
        assert_eq!(health_json["ollama"]["reachable"], Value::Bool(false));

        if let Some(previous) = previous {
            std::env::set_var("OLLAMA_BASE_URL", previous);
        } else {
            std::env::remove_var("OLLAMA_BASE_URL");
        }
    }

    #[tokio::test]
    async fn listen_defaults_to_cli_source_when_source_field_is_absent() {
        let _guard = env_guard();
        let previous = std::env::var("OLLAMA_BASE_URL").ok();
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

        let app = router(ServerState::new(test_config()).expect("server state"));

        let response_without_source = app
            .clone()
            .oneshot(multipart_listen_request(
                "radiobox-boundary-2",
                "RIFFfakeWAVE",
                None,
                None,
                None,
                None,
            ))
            .await
            .expect("listen response without source");
        let status_without_source = response_without_source.status();
        let body_without_source = to_bytes(response_without_source.into_body(), usize::MAX)
            .await
            .expect("body without source");

        let response_with_cli_source = app
            .oneshot(multipart_listen_request(
                "radiobox-boundary-3",
                "RIFFfakeWAVE",
                Some("cli"),
                None,
                None,
                None,
            ))
            .await
            .expect("listen response with source");
        let status_with_cli_source = response_with_cli_source.status();
        let body_with_cli_source = to_bytes(response_with_cli_source.into_body(), usize::MAX)
            .await
            .expect("body with source");

        assert_eq!(status_without_source, status_with_cli_source);
        assert_eq!(body_without_source, body_with_cli_source);

        if let Some(previous) = previous {
            std::env::set_var("OLLAMA_BASE_URL", previous);
        } else {
            std::env::remove_var("OLLAMA_BASE_URL");
        }
    }

    #[tokio::test]
    async fn listen_wakeword_metadata_keeps_response_envelope_unchanged_for_equivalent_wav() {
        let _guard = env_guard();
        let previous = std::env::var("OLLAMA_BASE_URL").ok();
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

        let app = router(ServerState::new(test_config()).expect("server state"));

        let response_cli = app
            .clone()
            .oneshot(multipart_listen_request(
                "radiobox-boundary-4",
                "RIFFfakeWAVE",
                Some("cli"),
                None,
                None,
                None,
            ))
            .await
            .expect("listen cli response");
        let status_cli = response_cli.status();
        let body_cli = to_bytes(response_cli.into_body(), usize::MAX)
            .await
            .expect("listen cli body");

        let response_wakeword = app
            .oneshot(multipart_listen_request(
                "radiobox-boundary-5",
                "RIFFfakeWAVE",
                Some("wakeword"),
                Some("4000"),
                Some("0.88"),
                Some("hey_jarvis"),
            ))
            .await
            .expect("listen wakeword response");
        let status_wakeword = response_wakeword.status();
        let body_wakeword = to_bytes(response_wakeword.into_body(), usize::MAX)
            .await
            .expect("listen wakeword body");

        assert_eq!(status_cli, status_wakeword);
        assert_eq!(body_cli, body_wakeword);

        if let Some(previous) = previous {
            std::env::set_var("OLLAMA_BASE_URL", previous);
        } else {
            std::env::remove_var("OLLAMA_BASE_URL");
        }
    }

    #[tokio::test]
    async fn listen_no_toolcall_attempts_implicit_unpause_and_keeps_error_response() {
        let _guard = env_guard();
        let previous = std::env::var("OLLAMA_BASE_URL").ok();
        let ollama = spawn_prose_ollama_stub().await;
        std::env::set_var("OLLAMA_BASE_URL", &ollama.base_url);

        let (resolver, requests) = spawn_unpause_tracking_resolver().await;
        let mut cfg = test_config();
        cfg.dry_run = false;
        cfg.resolver_url = resolver.base_url.clone();

        let app = router(ServerState::new(cfg).expect("server state"));

        let response = app
            .oneshot(multipart_listen_request(
                "radiobox-boundary-6",
                "RIFFfakeWAVE",
                Some("wakeword"),
                Some("4000"),
                Some("0.88"),
                Some("hey_jarvis"),
            ))
            .await
            .expect("listen wakeword response");

        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("listen wakeword body");
        let json: Value = serde_json::from_slice(&body).expect("listen wakeword JSON");

        assert_eq!(json["ok"], Value::Bool(false));
        assert_eq!(json["tool"], Value::Null);
        assert_eq!(json["result"], Value::Null);
        assert_eq!(json["error"]["kind"], Value::String("internal".to_string()));
        assert!(json["error"]["message"]
            .as_str()
            .expect("error message")
            .contains("model did not pick any tool"));

        let requests = requests.lock().expect("tracked requests lock");
        assert_eq!(requests.as_slice(), ["unpause"]);

        if let Some(previous) = previous {
            std::env::set_var("OLLAMA_BASE_URL", previous);
        } else {
            std::env::remove_var("OLLAMA_BASE_URL");
        }
    }

    // ----- shopping-list / WhatsApp bridge tests -----

    /// Spawn a stub WhatsApp bridge that records send calls and replies per the
    /// behaviour configured by `mode`. Returns base_url + a counter handle.
    #[derive(Clone, Copy)]
    enum BridgeMode {
        Success,
        SendFailedSuccessFalse,
        Unreachable5xx,
    }

    async fn spawn_whatsapp_bridge_stub(
        mode: BridgeMode,
    ) -> (TestServer, Arc<Mutex<Vec<Value>>>) {
        let calls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let calls_clone = calls.clone();

        let send_handler = move |Json(body): Json<Value>| {
            let calls = calls_clone.clone();
            async move {
                calls.lock().expect("calls lock").push(body);
                match mode {
                    BridgeMode::Success => (
                        StatusCode::OK,
                        Json(json!({ "success": true, "message": "ok" })),
                    )
                        .into_response(),
                    BridgeMode::SendFailedSuccessFalse => (
                        StatusCode::OK,
                        Json(json!({ "success": false, "message": "group not found" })),
                    )
                        .into_response(),
                    BridgeMode::Unreachable5xx => {
                        (StatusCode::INTERNAL_SERVER_ERROR, "down").into_response()
                    }
                }
            }
        };

        let router = Router::new()
            .route(
                "/api/health",
                get(|| async { Json(json!({ "status": "ok", "connected": true })) }),
            )
            .route("/api/send", post(send_handler));

        (spawn_server(router).await, calls)
    }

    fn config_with_bridge(bridge_url: &str, jid: &str) -> Config {
        let mut cfg = test_config();
        cfg.whatsapp_bridge_url = bridge_url.to_string();
        cfg.shopping_list_group_jid = jid.to_string();
        cfg
    }

    #[tokio::test]
    async fn add_to_shopping_list_returns_envelope_on_success() {
        let (bridge, calls) = spawn_whatsapp_bridge_stub(BridgeMode::Success).await;
        let cfg = config_with_bridge(&bridge.base_url, "fam-jid@g.us");
        let app = router(ServerState::new(cfg).expect("server state"));

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp/tools/add_to_shopping_list")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"item":"Could you Spaghetti  ","heard_text":"add spaghetti"}"#,
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body bytes");
        let json: Value = serde_json::from_slice(&body).expect("json");

        assert_eq!(json["ok"], Value::Bool(true));
        assert_eq!(json["tool"], Value::String("add_to_shopping_list".into()));
        assert_eq!(json["error"], Value::Null);
        assert_eq!(json["result"]["item"], Value::String("spaghetti".into()));
        assert_eq!(json["result"]["group_jid"], Value::String("fam-jid@g.us".into()));
        assert_eq!(json["result"]["tier"], Value::String("wa_send".into()));
        assert_eq!(json["result"]["wa_message_id"], Value::String("ok".into()));

        let calls = calls.lock().expect("calls");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["recipient"], Value::String("fam-jid@g.us".into()));
        assert_eq!(calls[0]["message"], Value::String("spaghetti".into()));
    }

    #[tokio::test]
    async fn add_to_shopping_list_validation_for_empty_item() {
        let (bridge, calls) = spawn_whatsapp_bridge_stub(BridgeMode::Success).await;
        let cfg = config_with_bridge(&bridge.base_url, "fam-jid@g.us");
        let app = router(ServerState::new(cfg).expect("server state"));

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp/tools/add_to_shopping_list")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"item":"","heard_text":"add"}"#))
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let json: Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(json["ok"], Value::Bool(false));
        assert_eq!(json["error"]["kind"], Value::String("validation".into()));

        // Bridge should NOT have been contacted.
        assert!(calls.lock().expect("calls").is_empty());
    }

    #[tokio::test]
    async fn add_to_shopping_list_returns_send_failed_on_bridge_success_false() {
        let (bridge, calls) =
            spawn_whatsapp_bridge_stub(BridgeMode::SendFailedSuccessFalse).await;
        let cfg = config_with_bridge(&bridge.base_url, "fam-jid@g.us");
        let app = router(ServerState::new(cfg).expect("server state"));

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp/tools/add_to_shopping_list")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"item":"bread","heard_text":"add bread"}"#,
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let json: Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(
            json["error"]["kind"],
            Value::String("whatsapp_send_failed".into())
        );

        // Exactly one call attempted (no retries).
        assert_eq!(calls.lock().expect("calls").len(), 1);
    }

    #[tokio::test]
    async fn add_to_shopping_list_returns_unreachable_on_bridge_5xx_no_retry() {
        let (bridge, calls) = spawn_whatsapp_bridge_stub(BridgeMode::Unreachable5xx).await;
        let cfg = config_with_bridge(&bridge.base_url, "fam-jid@g.us");
        let app = router(ServerState::new(cfg).expect("server state"));

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp/tools/add_to_shopping_list")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"item":"milk","heard_text":"add milk"}"#))
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let json: Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(
            json["error"]["kind"],
            Value::String("whatsapp_unreachable".into())
        );

        // Exactly one call attempted (no retries — see design.md D10).
        assert_eq!(calls.lock().expect("calls").len(), 1);
    }

    #[tokio::test]
    async fn health_includes_whatsapp_block() {
        let _guard = env_guard();
        let previous = std::env::var("OLLAMA_BASE_URL").ok();
        std::env::set_var("OLLAMA_BASE_URL", "http://127.0.0.1:1");

        let (bridge, _calls) = spawn_whatsapp_bridge_stub(BridgeMode::Success).await;
        let cfg = config_with_bridge(&bridge.base_url, "fam-jid@g.us");
        let app = router(ServerState::new(cfg).expect("server state"));

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let json: Value = serde_json::from_slice(&body).expect("json");

        assert_eq!(json["whatsapp"]["reachable"], Value::Bool(true));
        assert_eq!(
            json["whatsapp"]["group_jid"],
            Value::String("fam-jid@g.us".into())
        );
        assert!(json["whatsapp"]["base_url"].is_string());
        assert!(json["whatsapp"]["last_check"].is_string());
        // No `group_resolved` field — bridge has no list_chats over HTTP, see design.md D6.
        assert!(json["whatsapp"].get("group_resolved").is_none());

        if let Some(previous) = previous {
            std::env::set_var("OLLAMA_BASE_URL", previous);
        } else {
            std::env::remove_var("OLLAMA_BASE_URL");
        }
    }

    #[tokio::test]
    async fn add_to_shopping_list_validation_when_jid_unset() {
        // Default test_config has empty JID — calls should never reach the bridge.
        let app = router(ServerState::new(test_config()).expect("server state"));

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp/tools/add_to_shopping_list")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"item":"bread","heard_text":"add bread"}"#,
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let json: Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(json["error"]["kind"], Value::String("validation".into()));
    }

    // ==== voice-timers (Gemma-tool path, post-rework) ====================

    async fn spawn_ollama_returning_tool(
        name: &'static str,
        arguments: Value,
    ) -> TestServer {
        let arg_str = arguments.to_string();
        let router = Router::new()
            .route(
                "/api/tags",
                get(|| async { (StatusCode::OK, Json(json!({ "models": [] }))) }),
            )
            .route(
                "/v1/chat/completions",
                post(move || async move {
                    Json(json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "tool_calls": [{
                                    "id": "call_1",
                                    "type": "function",
                                    "function": { "name": name, "arguments": arg_str }
                                }]
                            }
                        }]
                    }))
                }),
            );
        spawn_server(router).await
    }

    /// Satellite stub whose `/chime/start` never returns — keeps
    /// `chime.is_active()` true across the duration of a test request.
    async fn spawn_hanging_satellite_stub() -> TestServer {
        let router = Router::new()
            .route(
                "/chime/start",
                post(|| async {
                    std::future::pending::<()>().await;
                    Json(json!({}))
                }),
            )
            .route(
                "/chime/stop",
                post(|| async { Json(json!({ "stopped": true })) }),
            );
        spawn_server(router).await
    }

    async fn post_say_text(app: Router, text: &str) -> (StatusCode, Value) {
        let body_str = serde_json::to_string(&json!({ "text": text })).unwrap();
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/say")
                    .header("content-type", "application/json")
                    .body(Body::from(body_str))
                    .expect("request"),
            )
            .await
            .expect("response");
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let json: Value = serde_json::from_slice(&bytes).expect("json");
        (status, json)
    }

    #[tokio::test]
    async fn say_start_timer_dispatches_and_returns_canned_ack() {
        let _guard = env_guard();
        let ollama = spawn_ollama_returning_tool(
            "start_timer",
            json!({ "duration_secs": 600, "heard_text": "set a 10 minute timer" }),
        )
        .await;
        std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

        let state = ServerState::new(test_config()).expect("server state");
        let app = router(state.clone());
        let (status, json) = post_say_text(app, "set a 10 minute timer").await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["tool"], Value::String("start_timer".into()));
        assert_eq!(json["result"]["command"], Value::String("start_timer".into()));
        assert_eq!(json["result"]["duration_secs"], json!(600));
        assert_eq!(
            json["result"]["canned_ack"],
            Value::String("timer-set-10-minutes.wav".into())
        );
        assert!(json["result"]["timer_id"].is_string());
        assert!(state.timer_service.snapshot().is_some());
    }

    #[tokio::test]
    async fn say_start_timer_unusual_duration_falls_back_to_piper_phrase() {
        let _guard = env_guard();
        let ollama = spawn_ollama_returning_tool(
            "start_timer",
            json!({ "duration_secs": 7, "heard_text": "set a 7 second timer" }),
        )
        .await;
        std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

        let app = router(ServerState::new(test_config()).expect("server state"));
        let (status, json) = post_say_text(app, "set a 7 second timer").await;
        assert_eq!(status, StatusCode::OK);
        assert!(json["result"]["canned_ack"].is_null());
        let phrase = json["result"]["tts_fallback_phrase"].as_str().unwrap();
        assert!(phrase.starts_with("Timer set for "), "got phrase: {phrase}");
    }

    #[tokio::test]
    async fn say_cancel_timer_clears_running_timer() {
        let _guard = env_guard();
        let ollama = spawn_ollama_returning_tool(
            "cancel_timer",
            json!({ "heard_text": "cancel the timer" }),
        )
        .await;
        std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

        let state = ServerState::new(test_config()).expect("server state");
        state.timer_service.set(std::time::Duration::from_secs(60));
        let app = router(state.clone());
        let (status, json) = post_say_text(app, "cancel the timer").await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["tool"], Value::String("cancel_timer".into()));
        assert_eq!(
            json["result"]["canned_ack"],
            Value::String("timer-cancelled.wav".into())
        );
        assert_eq!(json["result"]["had_timer"], Value::Bool(true));
        assert!(state.timer_service.snapshot().is_none());
    }

    #[tokio::test]
    async fn say_cancel_timer_with_no_timer_returns_no_timer_ack() {
        let _guard = env_guard();
        let ollama = spawn_ollama_returning_tool(
            "cancel_timer",
            json!({ "heard_text": "cancel the timer" }),
        )
        .await;
        std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

        let app = router(ServerState::new(test_config()).expect("server state"));
        let (status, json) = post_say_text(app, "cancel the timer").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["result"]["had_timer"], Value::Bool(false));
        assert_eq!(
            json["result"]["canned_ack"],
            Value::String("no-timer-running.wav".into())
        );
    }

    /// activations-buffer §3.4 — drive `/listen` end-to-end with capture
    /// enabled and verify both files land with the expected JSON payload.
    #[tokio::test]
    async fn listen_writes_activation_record_for_successful_turn() {
        let _guard = env_guard();
        let ollama = spawn_ollama_returning_tool(
            "start_timer",
            json!({ "duration_secs": 60, "heard_text": "set a one minute timer" }),
        )
        .await;
        std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

        let tmp = tempfile::TempDir::new().expect("tempdir");
        let mut cfg = test_config();
        cfg.activations_enabled = true;
        cfg.activations_dir = tmp.path().to_path_buf();
        cfg.activations_cap = 100;
        cfg.activations_max_wav_bytes = 400_000;

        let state = ServerState::new(cfg).expect("server state");
        let app = router(state);

        let response = app
            .oneshot(multipart_listen_request(
                "radiobox-activation-bound",
                "RIFFfakeWAVE-payload",
                Some("wakeword"),
                None,
                None,
                None,
            ))
            .await
            .expect("listen response");
        assert_eq!(response.status(), StatusCode::OK);

        // Fire-and-forget: spin briefly until the writer's spawned task lands.
        let mut found_stem: Option<String> = None;
        for _ in 0..100 {
            let mut stems = std::collections::BTreeSet::new();
            let mut rd = tokio::fs::read_dir(tmp.path()).await.expect("readdir");
            while let Some(e) = rd.next_entry().await.expect("entry") {
                let name = e.file_name().into_string().unwrap();
                if name.ends_with(".tmp") {
                    continue;
                }
                if let Some((stem, _)) = name.rsplit_once('.') {
                    stems.insert(stem.to_string());
                }
            }
            if let Some(s) = stems.into_iter().next() {
                found_stem = Some(s);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let stem = found_stem.expect("activation stem written");

        assert!(tmp.path().join(format!("{stem}.wav")).exists());
        let json_path = tmp.path().join(format!("{stem}.json"));
        let json_bytes = tokio::fs::read(&json_path).await.expect("read json");
        let parsed: Value = serde_json::from_slice(&json_bytes).expect("parse json");
        assert_eq!(parsed["schema"], json!("radiobox.activation/v1"));
        assert_eq!(parsed["intent"]["skill"], json!("monolithic"));
        assert_eq!(parsed["intent"]["via"], json!("llm"));
        assert_eq!(parsed["intent"]["command"], json!("start_timer"));
        assert_eq!(parsed["intent"]["args"]["duration_secs"], json!(60));
        assert_eq!(parsed["outcome"], json!("success"));
    }

    #[tokio::test]
    async fn say_extend_timer_appends_to_running_timer() {
        let _guard = env_guard();
        let ollama = spawn_ollama_returning_tool(
            "extend_timer",
            json!({ "delta_secs": 300, "heard_text": "add 5 minutes" }),
        )
        .await;
        std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

        let state = ServerState::new(test_config()).expect("server state");
        state.timer_service.set(std::time::Duration::from_secs(600));
        let app = router(state.clone());
        let (status, json) = post_say_text(app, "add 5 minutes").await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["tool"], Value::String("extend_timer".into()));
        assert_eq!(
            json["result"]["canned_ack"],
            Value::String("added-5-minutes.wav".into())
        );
        assert_eq!(json["result"]["had_timer"], Value::Bool(true));
        assert_eq!(
            state.timer_service.snapshot().unwrap().duration,
            std::time::Duration::from_secs(900)
        );
    }

    #[tokio::test]
    async fn say_query_timer_returns_piper_phrase_with_remaining() {
        let _guard = env_guard();
        let ollama = spawn_ollama_returning_tool(
            "query_timer",
            json!({ "heard_text": "how long left" }),
        )
        .await;
        std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

        let state = ServerState::new(test_config()).expect("server state");
        state.timer_service.set(std::time::Duration::from_secs(245));
        let app = router(state.clone());
        let (status, json) = post_say_text(app, "how long left").await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["tool"], Value::String("query_timer".into()));
        assert!(json["result"]["canned_ack"].is_null());
        let phrase = json["result"]["tts_fallback_phrase"].as_str().unwrap();
        assert!(phrase.contains("remaining"), "got phrase: {phrase}");
    }

    #[tokio::test]
    async fn say_stop_everything_cancels_running_timer() {
        let _guard = env_guard();
        let ollama = spawn_ollama_returning_tool(
            "stop_everything",
            json!({ "heard_text": "stop everything" }),
        )
        .await;
        std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

        let state = ServerState::new(test_config()).expect("server state");
        state.timer_service.set(std::time::Duration::from_secs(60));
        let app = router(state.clone());
        let (status, json) = post_say_text(app, "stop everything").await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["tool"], Value::String("stop_everything".into()));
        assert_eq!(json["result"]["cancelled_timer"], Value::Bool(true));
        assert_eq!(
            json["result"]["canned_ack"],
            Value::String("stopped-everything.wav".into())
        );
        assert!(state.timer_service.snapshot().is_none());
    }

    /// Chime context override (voice-timers §4.6, Decision 4): while a
    /// chime is firing, Gemma's `playback_control(stop)` is intercepted
    /// by the orchestrator and dispatched as silence_chime — NOT routed
    /// to the resolver stop. Bare "stop" silences the alarm; the radio
    /// keeps playing.
    #[tokio::test]
    async fn say_playback_stop_during_chime_overrides_to_silence() {
        let _guard = env_guard();
        let ollama = spawn_ollama_returning_tool(
            "playback_control",
            json!({ "action": "stop", "heard_text": "stop" }),
        )
        .await;
        std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

        let satellite = spawn_hanging_satellite_stub().await;
        let mut cfg = test_config();
        cfg.dry_run = false;
        cfg.satellite_url = satellite.base_url.clone();
        let state = ServerState::new(cfg).expect("server state");

        state.chime.fire();
        let started = std::time::Instant::now();
        while !state.chime.is_active() {
            if started.elapsed() > std::time::Duration::from_millis(200) {
                panic!("chime never went active");
            }
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }

        let app = router(state.clone());
        let (status, json) = post_say_text(app, "stop").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["tool"], Value::String("silence_chime".into()));
        assert_eq!(json["result"]["command"], Value::String("silence_chime".into()));
    }

    /// voice-timers §7.4 — bare "stop" with NO chime active falls through
    /// to the LLM's playback_control(stop) path unchanged. Regression
    /// check: the chime-context override (§4.6) MUST NOT fire when the
    /// chime is idle.
    #[tokio::test]
    async fn say_bare_stop_without_chime_falls_through_to_playback_control() {
        let _guard = env_guard();
        let ollama = spawn_ollama_returning_tool(
            "playback_control",
            json!({ "action": "stop", "heard_text": "stop" }),
        )
        .await;
        std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

        let state = ServerState::new(test_config()).expect("server state");
        // Chime MUST be idle for this regression check.
        assert!(!state.chime.is_active());
        let app = router(state.clone());

        let (status, json) = post_say_text(app, "stop").await;
        assert_eq!(status, StatusCode::OK);
        // Tool stays as the LLM's playback_control choice — NOT silenced
        // into silence_chime.
        assert_eq!(json["tool"], Value::String("playback_control".into()));
        assert_ne!(json["tool"], Value::String("silence_chime".into()));
    }

    /// voice-timers §8.2 — RADIOBOX_TIMERS_ENABLED=false short-circuits
    /// all seven timer tools without touching TimerService / chime /
    /// resolver. Verified by checking the response body and that the
    /// timer service stays empty after a start_timer call.
    #[tokio::test]
    async fn say_start_timer_returns_feature_disabled_when_flag_off() {
        let _guard = env_guard();
        let ollama = spawn_ollama_returning_tool(
            "start_timer",
            json!({ "duration_secs": 600, "heard_text": "set a 10 minute timer" }),
        )
        .await;
        std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

        let mut cfg = test_config();
        cfg.timers_enabled = false;
        let state = ServerState::new(cfg).expect("server state");
        let app = router(state.clone());

        let (status, json) = post_say_text(app, "set a 10 minute timer").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["tool"], Value::String("start_timer".into()));
        assert_eq!(
            json["result"]["state"],
            Value::String("feature_disabled".into())
        );
        assert!(
            state.timer_service.snapshot().is_none(),
            "feature_disabled MUST NOT mutate timer state"
        );
    }

    #[tokio::test]
    async fn listen_start_timer_via_audio_round_trip() {
        let _guard = env_guard();
        let ollama = spawn_ollama_returning_tool(
            "start_timer",
            json!({ "duration_secs": 600, "heard_text": "set a 10 minute timer" }),
        )
        .await;
        std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

        let state = ServerState::new(test_config()).expect("server state");
        let app = router(state.clone());
        let response = app
            .oneshot(multipart_listen_request(
                "radiobox-bdy-st",
                "RIFFfakeWAVE",
                None,
                None,
                None,
                None,
            ))
            .await
            .expect("listen response");

        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let json: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["tool"], Value::String("start_timer".into()));
        assert_eq!(
            json["result"]["canned_ack"],
            Value::String("timer-set-10-minutes.wav".into())
        );
        assert!(state.timer_service.snapshot().is_some());
    }

    #[tokio::test]
    async fn listen_playback_stop_during_chime_overrides_to_silence() {
        let _guard = env_guard();
        let ollama = spawn_ollama_returning_tool(
            "playback_control",
            json!({ "action": "stop", "heard_text": "stop" }),
        )
        .await;
        std::env::set_var("OLLAMA_BASE_URL", ollama.base_url.clone());

        let satellite = spawn_hanging_satellite_stub().await;
        let mut cfg = test_config();
        cfg.dry_run = false;
        cfg.satellite_url = satellite.base_url.clone();
        let state = ServerState::new(cfg).expect("server state");

        state.chime.fire();
        let started = std::time::Instant::now();
        while !state.chime.is_active() {
            if started.elapsed() > std::time::Duration::from_millis(200) {
                panic!("chime never went active");
            }
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }

        let app = router(state.clone());
        let response = app
            .oneshot(multipart_listen_request(
                "radiobox-bdy-cs",
                "RIFFfakeWAVE",
                None,
                None,
                None,
                None,
            ))
            .await
            .expect("listen response");

        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let json: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["tool"], Value::String("silence_chime".into()));
    }

    mod speak_confirm_canned_tests {
        use super::super::speak_confirm;
        use crate::config::Config;
        use crate::server::ServerState;
        use axum::routing::post;
        use axum::{Json, Router};
        use serde_json::{json, Value};
        use std::sync::{Arc, Mutex};

        fn cfg_with_satellite(satellite_url: String, tts_url: String) -> Config {
            Config {
                http_listen: "127.0.0.1:0".to_string(),
                resolver_url: "http://127.0.0.1:9".to_string(),
                socks_proxy: None,
                vm_ssh: None,
                dry_run: false, // real client paths
                tts_url,
                tts_enabled: true,
                tts_timeout_secs: 5,
                whatsapp_bridge_url: "http://127.0.0.1:1".to_string(),
                shopping_list_group_jid: String::new(),
                timer_state_path: std::env::temp_dir()
                    .join(format!("radiobox-test-timer-{}.json", uuid::Uuid::new_v4())),
                satellite_url,
                chime_file: "timer-fire.wav".to_string(),
                timers_enabled: true,
                asr_enabled: false,
                asr_url: "http://127.0.0.1:8645".to_string(),
                asr_timeout_ms: 500,
                asr_fallback: crate::config::AsrFallback::GemmaAudio,
                activations_enabled: false,
                activations_dir: std::env::temp_dir()
                    .join(format!("radiobox-test-activations-{}", uuid::Uuid::new_v4())),
                activations_cap: 100,
                activations_max_wav_bytes: 400_000,
            }
        }

        async fn spawn(router: Router) -> String {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
            format!("http://{}", addr)
        }

        async fn spawn_satellite_202() -> (String, Arc<Mutex<Vec<String>>>) {
            let calls = Arc::new(Mutex::new(Vec::new()));
            let tracked = calls.clone();
            let router = Router::new().route(
                "/play-canned/:id",
                post(move |axum::extract::Path(id): axum::extract::Path<String>| {
                    let tracked = tracked.clone();
                    async move {
                        tracked.lock().unwrap().push(id.clone());
                        (
                            axum::http::StatusCode::ACCEPTED,
                            Json(json!({ "id": id, "dispatched": true })),
                        )
                    }
                }),
            );
            (spawn(router).await, calls)
        }

        async fn spawn_satellite_404() -> String {
            let router = Router::new().route(
                "/play-canned/:id",
                post(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                    (
                        axum::http::StatusCode::NOT_FOUND,
                        Json(json!({ "error": "unknown_canned_id", "id": id })),
                    )
                }),
            );
            spawn(router).await
        }

        async fn spawn_piper_stub() -> (String, Arc<Mutex<usize>>) {
            let count = Arc::new(Mutex::new(0usize));
            let tracked = count.clone();
            let router = Router::new().route(
                "/speak",
                post(move |Json(_): Json<Value>| {
                    let tracked = tracked.clone();
                    async move {
                        *tracked.lock().unwrap() += 1;
                        Json(json!({
                            "success": true,
                            "duration_ms": 1234,
                            "audio_out": "default",
                            "voice": "en_GB-northern_english_male-medium",
                            "chars": 18,
                        }))
                    }
                }),
            );
            (spawn(router).await, count)
        }

        #[tokio::test]
        async fn canned_match_skips_piper_and_calls_satellite() {
            let (sat_url, sat_calls) = spawn_satellite_202().await;
            let (piper_url, piper_count) = spawn_piper_stub().await;
            let state =
                Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());

            let diag = speak_confirm(&state, "Playing BBC Radio 4")
                .await
                .expect("canned diagnostic");
            assert!(diag.success);
            assert_eq!(diag.voice.as_deref(), Some("canned"));
            assert_eq!(*piper_count.lock().unwrap(), 0, "Piper must not be called");
            assert_eq!(
                sat_calls.lock().unwrap().as_slice(),
                &["playing_radio_4".to_string()]
            );
        }

        #[tokio::test]
        async fn satellite_404_falls_back_to_piper() {
            let sat_url = spawn_satellite_404().await;
            let (piper_url, piper_count) = spawn_piper_stub().await;
            let state =
                Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());

            let diag = speak_confirm(&state, "Playing BBC Radio 4")
                .await
                .expect("Piper diagnostic on fallback");
            assert!(diag.success);
            assert_eq!(
                diag.voice.as_deref(),
                Some("en_GB-northern_english_male-medium"),
                "voice must be Piper, not canned"
            );
            assert_eq!(*piper_count.lock().unwrap(), 1, "Piper called exactly once");
        }

        #[tokio::test]
        async fn non_canned_text_calls_piper_directly() {
            let (sat_url, sat_calls) = spawn_satellite_202().await;
            let (piper_url, piper_count) = spawn_piper_stub().await;
            let state =
                Arc::new(ServerState::new(cfg_with_satellite(sat_url, piper_url)).unwrap());

            let diag = speak_confirm(&state, "Now playing Front Row")
                .await
                .expect("Piper diagnostic");
            assert!(diag.success);
            assert_eq!(
                diag.voice.as_deref(),
                Some("en_GB-northern_english_male-medium")
            );
            assert_eq!(*piper_count.lock().unwrap(), 1);
            assert!(
                sat_calls.lock().unwrap().is_empty(),
                "satellite must not be called for non-canned text"
            );
        }
    }

    mod join_confirm_and_play_tests {
        use super::super::{join_confirm_and_play, AppError};
        use crate::tts::{TtsDiagnostic, TtsError};
        use serde_json::json;
        use std::time::Duration;
        use tokio::time::Instant;

        fn ok_diag() -> Option<TtsDiagnostic> {
            Some(TtsDiagnostic::failure(TtsError::Internal {
                message: "stub".to_string(),
            }))
        }

        // Step A 1.1 — sequential baseline: assert that *without* join,
        // wall-clock is the sum of the two arms. Sanity-check that the
        // paused-time test surface is sensitive to ordering.
        #[tokio::test(start_paused = true)]
        async fn sequential_arms_take_sum_of_durations() {
            let start = Instant::now();
            tokio::time::sleep(Duration::from_secs(2)).await;
            tokio::time::sleep(Duration::from_secs(6)).await;
            let elapsed = start.elapsed();
            assert!(
                elapsed >= Duration::from_millis(7500),
                "expected ≥ 7.5s sequential, got {:?}",
                elapsed
            );
        }

        // Step A 1.3 — concurrent: join_confirm_and_play runs both arms
        // concurrently, so wall-clock is approximately max(arms), not sum.
        #[tokio::test(start_paused = true)]
        async fn join_runs_arms_concurrently() {
            let start = Instant::now();
            let confirm = async {
                tokio::time::sleep(Duration::from_secs(2)).await;
                ok_diag()
            };
            let resolve = async {
                tokio::time::sleep(Duration::from_secs(6)).await;
                Ok(json!({ "ok": true }))
            };
            let (result, tts) = join_confirm_and_play(confirm, resolve)
                .await
                .expect("join should succeed");
            let elapsed = start.elapsed();
            assert!(
                elapsed <= Duration::from_millis(6500),
                "expected ≤ 6.5s concurrent, got {:?}",
                elapsed
            );
            assert_eq!(result["ok"], json!(true));
            assert!(tts.is_some(), "confirmation diagnostic preserved");
        }

        // Step A 1.4 — confirm errors, resolve succeeds: outcome is Ok and
        // the (failure) diagnostic is preserved for the caller to attach.
        #[tokio::test(start_paused = true)]
        async fn confirm_failure_does_not_override_resolver_success() {
            let confirm = async {
                tokio::time::sleep(Duration::from_secs(2)).await;
                Some(TtsDiagnostic::failure(TtsError::Unreachable {
                    base_url: "http://stub".to_string(),
                }))
            };
            let resolve = async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                Ok(json!({ "tool": "play_live_radio", "ok": true }))
            };
            let (result, tts) = join_confirm_and_play(confirm, resolve)
                .await
                .expect("Ok preserved when only confirm fails");
            assert_eq!(result["ok"], json!(true));
            let tts = tts.expect("diagnostic present");
            assert!(tts.attempted);
            assert!(!tts.success);
            assert_eq!(
                tts.error.as_ref().map(|e| e.kind.as_str()),
                Some("tts_unreachable")
            );
        }

        // Step C 3.1 — post-action sequential baseline: with Piper-rendered
        // confirmation (~800ms) AFTER the resolver call (~500ms), wall-clock
        // is the sum (≥ 1.2s).
        #[tokio::test(start_paused = true)]
        async fn post_action_sequential_takes_sum() {
            let start = Instant::now();
            tokio::time::sleep(Duration::from_millis(500)).await; // resolver
            tokio::time::sleep(Duration::from_millis(800)).await; // Piper
            let elapsed = start.elapsed();
            assert!(
                elapsed >= Duration::from_millis(1200),
                "expected ≥ 1.2s sequential, got {:?}",
                elapsed
            );
        }

        // Step C 3.3 — post-action concurrent: with the canned short-circuit
        // (Step B) collapsing TTS to ~10ms RPC and `tokio::join!` running it
        // alongside the resolver, wall-clock is dominated by the resolver
        // arm and stays under 600ms.
        #[tokio::test(start_paused = true)]
        async fn post_action_join_with_canned_stays_under_600ms() {
            let start = Instant::now();
            let resolver = async {
                tokio::time::sleep(Duration::from_millis(500)).await;
                Ok(json!({ "command": "stop" }))
            };
            let confirm = async {
                tokio::time::sleep(Duration::from_millis(10)).await; // canned
                ok_diag()
            };
            let (result, _tts) = join_confirm_and_play(confirm, resolver)
                .await
                .expect("join should succeed");
            let elapsed = start.elapsed();
            assert!(
                elapsed <= Duration::from_millis(600),
                "expected ≤ 600ms, got {:?}",
                elapsed
            );
            assert_eq!(result["command"], json!("stop"));
        }

        // Step A 1.5 — resolver errors: the in-flight confirmation is allowed
        // to complete (tokio::join! has no cancellation), and its diagnostic
        // is attached to the resulting VoiceExecutionError.
        #[tokio::test(start_paused = true)]
        async fn resolver_failure_preserves_in_flight_confirmation() {
            let start = Instant::now();
            let confirm = async {
                tokio::time::sleep(Duration::from_secs(2)).await;
                ok_diag()
            };
            let resolve = async {
                tokio::time::sleep(Duration::from_millis(500)).await;
                Err::<serde_json::Value, _>(AppError::ResolverUnreachable {
                    tool: Some("play_live_radio".to_string()),
                    message: "connection refused".to_string(),
                })
            };
            let err = join_confirm_and_play(confirm, resolve)
                .await
                .expect_err("resolver error propagates");
            let elapsed = start.elapsed();
            // confirmation was not cancelled — wall-clock reflects the slower arm.
            assert!(
                elapsed >= Duration::from_millis(1900),
                "confirm should run to completion (~2s), got {:?}",
                elapsed
            );
            assert!(
                err.confirmation_tts.is_some(),
                "confirmation diagnostic preserved on resolver failure"
            );
            assert!(err.error_tts.is_none());
            assert!(err.speak_error_on_failure);
        }
    }
}
