use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_common::tool_schemas::{
    tool_definitions, PlayLiveRadioArgs, PlayPodcastArgs, PlayProgrammeArgs, PlaybackControlArgs,
    PlaybackControlRequestAction, SearchBbcSoundsArgs,
};
use radiobox_common::types::ContentType;
use radiobox_voice::{Input, ResolvedCommand, ResolvedPlayable, VoiceConfig, VoiceError};
use serde::Serialize;
use serde_json::{json, Value};

use crate::resolve::{self, PlaybackEnvelope};
use crate::server::{
    now_rfc3339, CachedDependencyHealth, DependencyHealth, HealthResponse, NowPlayingState,
    OrchestratorHealth, ServerState,
};
use crate::tts::{TtsAttempts, TtsDiagnostic};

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
enum AppError {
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
            | AppError::Internal { message, .. } => message,
        }
    }

    fn tool(&self) -> Option<String> {
        match self {
            AppError::Validation { tool, .. }
            | AppError::ResolverUnreachable { tool, .. }
            | AppError::OllamaUnreachable { tool, .. }
            | AppError::ResolveFailed { tool, .. }
            | AppError::PlaybackFailed { tool, .. }
            | AppError::Internal { tool, .. } => tool.clone(),
            AppError::UnknownEntity { tool, .. } => Some(tool.clone()),
        }
    }

    fn status(&self) -> StatusCode {
        match self {
            AppError::Validation { .. } => StatusCode::BAD_REQUEST,
            AppError::UnknownEntity { .. } => StatusCode::NOT_FOUND,
            AppError::ResolverUnreachable { .. } | AppError::OllamaUnreachable { .. } => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            AppError::ResolveFailed { .. } | AppError::PlaybackFailed { .. } => {
                StatusCode::BAD_GATEWAY
            }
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

    Json(HealthResponse {
        orchestrator: OrchestratorHealth {
            running: true,
            version: state.version.to_string(),
            started_at: state.started_at.clone(),
        },
        ollama,
        resolver,
        tts,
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
        "play_podcast" => {
            let args: PlayPodcastArgs = serde_json::from_value(body)
                .map_err(|err| AppError::validation(Some(tool.clone()), err.to_string()))?;
            let result = execute_resolve_and_play(
                &state,
                "play_podcast",
                ContentType::Podcast,
                &args.podcast,
                Some(args.heard_text),
            )
            .await?;
            Ok(ok(Some("play_podcast"), result))
        }
        "play_programme" => {
            let args: PlayProgrammeArgs = serde_json::from_value(body)
                .map_err(|err| AppError::validation(Some(tool.clone()), err.to_string()))?;
            let result = execute_resolve_and_play(
                &state,
                "play_programme",
                ContentType::OnDemand,
                &args.programme,
                Some(args.heard_text),
            )
            .await?;
            Ok(ok(Some("play_programme"), result))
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
    State(state): State<Arc<ServerState>>,
    payload: Result<Json<SayRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let request = match payload {
        Ok(payload) => payload.0,
        Err(err) => {
            let error = AppError::validation(None, err.body_text());
            return voice_error_response(&state, error, None, None).await;
        }
    };
    let voice_cfg = VoiceConfig::default();
    let resolved = match radiobox_voice::intent(Input::Text(request.text), &voice_cfg).await {
        Ok(resolved) => resolved,
        Err(err) => {
            let error = map_voice_error(err, None);
            return voice_error_response(&state, error, None, None).await;
        }
    };
    process_resolved_listen(&state, resolved).await
}

async fn post_listen(State(state): State<Arc<ServerState>>, mut multipart: Multipart) -> Response {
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
                let error = AppError::validation(None, err.to_string());
                return finalize_listen_error(&state, error, None, None, true).await;
            }
        };
        let field_name = field.name().map(ToString::to_string);
        let data = match field.bytes().await {
            Ok(data) => data,
            Err(err) => {
                let error = AppError::validation(None, err.to_string());
                return finalize_listen_error(&state, error, None, None, true).await;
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
            let error = AppError::validation(None, "multipart body must include a WAV file");
            return finalize_listen_error(&state, error, None, None, true).await;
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

    let voice_cfg = VoiceConfig::default();
    let resolved = match radiobox_voice::intent(Input::Audio(bytes), &voice_cfg).await {
        Ok(resolved) => resolved,
        Err(err) => {
            let should_speak_error_tts = !suppress_wakeword_no_toolcall_error_tts(&source, &err);
            let error = map_voice_error(err, None);
            return finalize_listen_error(&state, error, None, None, should_speak_error_tts)
                .await;
        }
    };
    process_resolved_listen(&state, resolved).await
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
pub(crate) fn should_unpause_after(playable: &ResolvedPlayable) -> bool {
    use radiobox_voice::PlaybackAction;
    !matches!(
        playable,
        ResolvedPlayable::LiveStation(_)
            | ResolvedPlayable::Podcast(_)
            | ResolvedPlayable::Programme(_)
            | ResolvedPlayable::Playback(PlaybackAction::Stop)
            | ResolvedPlayable::Playback(PlaybackAction::Pause)
            | ResolvedPlayable::Playback(PlaybackAction::Resume)
    )
}

/// Process a resolved command (from voice intent) and return the `/listen` response.
/// This is the seam extracted from `post_listen` so implicit-unpause logic can be
/// tested without requiring a real Ollama or audio WAV.
pub(crate) async fn process_resolved_listen(
    state: &Arc<ServerState>,
    resolved: ResolvedCommand,
) -> Response {
    let tool = resolved_tool_name(&resolved);
    let result = execute_voice_resolved_command(state, &resolved).await;

    if should_unpause_after(&resolved.playable) {
        attempt_implicit_unpause(state).await;
    }

    match result {
        Ok(result) => ok(Some(tool), result).into_response(),
        Err(error) => {
            voice_error_response(state, error.source, error.confirmation_tts, error.error_tts)
                .await
        }
    }
}

async fn attempt_implicit_unpause(state: &Arc<ServerState>) {
    if let Err(err) = resolve::unpause(state.config.as_ref()).await {
        tracing::warn!(error = %err, "implicit unpause failed; audio may remain paused");
    }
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
        "podcast_id": (content_type == ContentType::Podcast).then_some(name),
        "programme": (content_type == ContentType::OnDemand).then_some(name),
    }))
}

struct VoiceExecutionError {
    source: AppError,
    confirmation_tts: Option<TtsDiagnostic>,
    error_tts: Option<TtsDiagnostic>,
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
        ResolvedPlayable::Podcast(id) => {
            execute_voice_play(
                state,
                "play_podcast",
                ContentType::Podcast,
                id,
                Some(resolved.heard_text.clone()),
                play_confirmation_text(&resolved.playable),
            )
            .await
        }
        ResolvedPlayable::Programme(name) => {
            execute_voice_play_deferred(
                state,
                "play_programme",
                ContentType::OnDemand,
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
            )
            .await
        }
        ResolvedPlayable::Playback(action) => {
            let confirmation = match action {
                radiobox_voice::PlaybackAction::Pause => "Paused".to_string(),
                radiobox_voice::PlaybackAction::Stop => "Stopped".to_string(),
                radiobox_voice::PlaybackAction::Resume => "Resumed playback".to_string(),
                other => format!(
                    "Playback control {} is not supported yet",
                    playback_action_label(*other)
                ),
            };
            execute_voice_post_action(state, resolved, confirmation).await
        }
        ResolvedPlayable::NowPlaying => {
            let mut result = execute_resolved_command(state, resolved)
                .await
                .map_err(|source| VoiceExecutionError {
                    source,
                    confirmation_tts: None,
                    error_tts: None,
                })?;
            let confirmation = now_playing_confirmation_text(&result);
            let tts = speak_for_voice(state, &confirmation).await;
            attach_tts_diagnostic(&mut result, tts);
            Ok(result)
        }
    }
}

/// Optimistic play: speak confirmation first, then invoke resolver /play.
/// Used for LiveStation and canonical Podcast where canonical IDs exist.
async fn execute_voice_play(
    state: &Arc<ServerState>,
    tool: &str,
    content_type: ContentType,
    name: &str,
    heard_text: Option<String>,
    confirmation: String,
) -> Result<Value, VoiceExecutionError> {
    let confirmation_tts = speak_for_voice(state, &confirmation).await;
    match execute_resolve_and_play(state, tool, content_type, name, heard_text).await {
        Ok(mut result) => {
            attach_tts_diagnostic(&mut result, confirmation_tts);
            Ok(result)
        }
        Err(source) => Err(VoiceExecutionError {
            source,
            confirmation_tts,
            error_tts: None,
        }),
    }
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
            let confirmation_tts = speak_for_voice(state, &confirmation).await;
            attach_tts_diagnostic(&mut result, confirmation_tts);
            Ok(result)
        }
        Err(source) => {
            let error_tts = speak_for_voice(state, spoken_error_message(&source)).await;
            Err(VoiceExecutionError {
                source,
                confirmation_tts: None,
                error_tts,
            })
        }
    }
}

async fn execute_voice_post_action(
    state: &Arc<ServerState>,
    resolved: &ResolvedCommand,
    confirmation: String,
) -> Result<Value, VoiceExecutionError> {
    match execute_resolved_command(state, resolved).await {
        Ok(mut result) => {
            let tts = speak_for_voice(state, &confirmation).await;
            attach_tts_diagnostic(&mut result, tts);
            Ok(result)
        }
        Err(source) => Err(VoiceExecutionError {
            source,
            confirmation_tts: None,
            error_tts: None,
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
        ResolvedPlayable::Podcast(id) => {
            execute_resolve_and_play(
                state,
                "play_podcast",
                ContentType::Podcast,
                id,
                Some(resolved.heard_text.clone()),
            )
            .await
        }
        ResolvedPlayable::Programme(name) => {
            execute_resolve_and_play(
                state,
                "play_programme",
                ContentType::OnDemand,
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
                    Some("tier1") => ContentType::Podcast,
                    Some("tier3") => ContentType::OnDemand,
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

async fn record_playback_envelope(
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

async fn speak_for_voice(state: &Arc<ServerState>, text: &str) -> Option<TtsDiagnostic> {
    let tts_client = state.tts_client.as_ref()?;
    Some(match tts_client.speak(text).await {
        Ok(response) => TtsDiagnostic::success(response),
        Err(error) => TtsDiagnostic::failure(error),
    })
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
        None if should_speak_error_tts => speak_for_voice(state, spoken_error_message(&error)).await,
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
        ResolvedPlayable::Podcast(id) => format!("Playing {}", podcast_label(id)),
        ResolvedPlayable::Programme(name) => format!("Playing {name}"),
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
    match error {
        AppError::Validation { .. } => "Sorry, I could not use that request.",
        AppError::UnknownEntity { .. } => "Sorry, I could not find that BBC audio.",
        AppError::ResolverUnreachable { .. } => "Sorry, I cannot reach playback right now.",
        AppError::OllamaUnreachable { .. } => "Sorry, I cannot understand speech right now.",
        AppError::ResolveFailed { .. } => "Sorry, I could not resolve that BBC audio.",
        AppError::PlaybackFailed { .. } => "Sorry, I could not control playback.",
        AppError::Internal { .. } => "Sorry, something went wrong.",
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

fn podcast_label(id: &str) -> &'static str {
    match id {
        "b006qykl" => "In Our Time",
        "b006qnmr" => "Desert Island Discs",
        "b006qpgr" => "Woman's Hour",
        "b006qj9z" => "Today",
        "b006r4wl" => "The Rest Hour",
        "b006qshd" => "More or Less",
        "b006qjlq" => "From Our Own Correspondent",
        _ => "that BBC programme",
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

#[derive(Clone, Copy)]
enum DependencyKey {
    Ollama,
    Resolver,
}

async fn dependency_health(state: &Arc<ServerState>, key: DependencyKey) -> DependencyHealth {
    {
        let cache = state.health_cache.read().await;
        let cached = match key {
            DependencyKey::Ollama => cache.ollama.as_ref(),
            DependencyKey::Resolver => cache.resolver.as_ref(),
        };
        if let Some(cached) = cached {
            if cached.cached_at.elapsed() < Duration::from_secs(5) {
                return cached.health.clone();
            }
        }
    }

    let health = match key {
        DependencyKey::Ollama => probe_ollama(state).await,
        DependencyKey::Resolver => probe_resolver(state).await,
    };

    let mut cache = state.health_cache.write().await;
    let entry = CachedDependencyHealth {
        cached_at: std::time::Instant::now(),
        health: health.clone(),
    };
    match key {
        DependencyKey::Ollama => cache.ollama = Some(entry),
        DependencyKey::Resolver => cache.resolver = Some(entry),
    }

    health
}

async fn probe_ollama(state: &Arc<ServerState>) -> DependencyHealth {
    let base_url =
        std::env::var("OLLAMA_BASE_URL").unwrap_or_else(|_| "http://localhost:11434".to_string());
    let url = format!("{}/api/tags", base_url.trim_end_matches('/'));
    match state.client.get(&url).send().await {
        Ok(resp) => DependencyHealth {
            reachable: resp.status().is_success(),
            base_url,
            last_check: now_rfc3339(),
            enabled: None,
            reason: (!resp.status().is_success()).then(|| format!("HTTP {}", resp.status())),
        },
        Err(err) => DependencyHealth {
            reachable: false,
            base_url,
            last_check: now_rfc3339(),
            enabled: None,
            reason: Some(err.to_string()),
        },
    }
}

async fn probe_resolver(state: &Arc<ServerState>) -> DependencyHealth {
    let base_url = state.config.resolver_url.clone();
    let url = format!("{}/health", base_url.trim_end_matches('/'));
    match state.client.get(&url).send().await {
        Ok(resp) => DependencyHealth {
            reachable: resp.status().is_success(),
            base_url,
            last_check: now_rfc3339(),
            enabled: None,
            reason: (!resp.status().is_success()).then(|| format!("HTTP {}", resp.status())),
        },
        Err(err) => DependencyHealth {
            reachable: false,
            base_url,
            last_check: now_rfc3339(),
            enabled: None,
            reason: Some(err.to_string()),
        },
    }
}

async fn dependency_health_tts(state: &Arc<ServerState>) -> DependencyHealth {
    // Check cache first
    {
        let cache = state.health_cache.read().await;
        if let Some(cached) = cache.tts.as_ref() {
            if cached.cached_at.elapsed() < Duration::from_secs(5) {
                return cached.health.clone();
            }
        }
    }

    let health = if let Some(tts_client) = state.tts_client.as_ref() {
        // Probe the TTS service
        let base_url = tts_client.base_url().to_string();
        let enabled = tts_client.is_enabled();
        match tts_client.health().await {
            Ok(_) => DependencyHealth {
                reachable: true,
                base_url,
                last_check: now_rfc3339(),
                enabled: Some(enabled),
                reason: None,
            },
            Err(_) => DependencyHealth {
                reachable: false,
                base_url,
                last_check: now_rfc3339(),
                enabled: Some(enabled),
                reason: Some("TTS service unreachable".to_string()),
            },
        }
    } else {
        // TTS not enabled
        DependencyHealth {
            reachable: false,
            base_url: state.config.tts_url.clone(),
            last_check: now_rfc3339(),
            enabled: Some(false),
            reason: Some("TTS disabled".to_string()),
        }
    };

    // Update cache
    let mut cache = state.health_cache.write().await;
    let entry = CachedDependencyHealth {
        cached_at: std::time::Instant::now(),
        health: health.clone(),
    };
    cache.tts = Some(entry);

    health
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

fn map_resolve_error(tool: &str, error: crate::resolve::ResolverError) -> AppError {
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
        ResolvedPlayable::Podcast(_) => "play_podcast",
        ResolvedPlayable::Programme(_) => "play_programme",
        ResolvedPlayable::Search(_) => "search_bbc_sounds",
        ResolvedPlayable::Playback(_) => "playback_control",
        ResolvedPlayable::NowPlaying => "now_playing",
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
    async fn get_tool_schemas_returns_six_contract_names() {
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
                "play_podcast",
                "play_programme",
                "search_bbc_sounds",
                "playback_control",
                "now_playing",
            ]
        );
    }

    #[tokio::test]
    async fn listen_returns_503_when_ollama_is_unreachable_and_health_stays_200() {
        let _guard = env_lock().lock().expect("env lock");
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
        let _guard = env_lock().lock().expect("env lock");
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
        let _guard = env_lock().lock().expect("env lock");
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
        let _guard = env_lock().lock().expect("env lock");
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
}