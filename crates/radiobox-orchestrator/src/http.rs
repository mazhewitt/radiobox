use std::sync::Arc;
use std::time::Instant;

use axum::extract::{Multipart, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_asr_client::AsrClientError;
use radiobox_common::span::{run_with_turn_id, SpanGuard};
use radiobox_common::skill_prompts::default_intent_tools;
use radiobox_common::tool_schemas::{
    AddToShoppingListArgs, PlayAudioArgs, PlayLiveRadioArgs, PlaybackControlArgs,
    PlaybackControlRequestAction, SearchBbcSoundsArgs,
};
use radiobox_common::types::ContentType;
use radiobox_common::TURN_ID_HEADER;
use radiobox_voice::{VoiceConfig, VoiceError};
use serde::Serialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::config::AsrFallback;
use crate::confirmation::{dispatch_confirmation, speak_error};
use crate::health::{
    dependency_health, dependency_health_tts, dependency_health_whatsapp, DependencyKey,
};
use crate::resolve::{self, PlaybackEnvelope};
use crate::server::{HealthResponse, NowPlayingState, OrchestratorHealth, ServerState};
use crate::spotify::{Provider, SpotifyError};
use crate::tts::{TtsAttempts, TtsDiagnostic};
use crate::whatsapp::{normalize_item, BridgeError};

pub fn router(state: Arc<ServerState>) -> Router {
    Router::new()
        .route("/health", get(get_health))
        .route("/mcp/tools", get(get_tool_schemas))
        .route("/mcp/tools/now_playing", get(get_now_playing))
        .route("/mcp/tools/:tool", post(post_tool))
        .route("/listening/start", post(post_listening_start))
        .route("/listening/cancel", post(post_listening_cancel))
        .route("/listen", post(post_listen))
        .route("/say", post(post_say))
        .route("/voice/warmup", post(post_voice_warmup))
        .route(
            "/whatsapp/inbound",
            post(crate::whatsapp_inbound::post_whatsapp_inbound),
        )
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

/// Map an `AppError` to the protocol-side `SkillFailure`. The reverse
/// (`skill_failure_to_app_error`) reconstructs the same variant from the
/// skill failure so the HTTP error mapping is exactly the same.
pub(crate) fn app_error_to_skill_failure(err: AppError) -> radiobox_voice::SkillFailure {
    use radiobox_voice::SkillFailureKind as K;
    let kind = match &err {
        AppError::Validation { .. } => K::Validation,
        AppError::UnknownEntity { .. } => K::UnknownEntity,
        AppError::ResolverUnreachable { .. } => K::ResolverUnreachable,
        AppError::OllamaUnreachable { .. } => K::OllamaUnreachable,
        AppError::ResolveFailed { .. } => K::ResolveFailed,
        AppError::PlaybackFailed { .. } => K::PlaybackFailed,
        AppError::Internal { .. } => K::Internal,
        AppError::WhatsAppUnreachable { .. } => K::WhatsAppUnreachable,
        AppError::WhatsAppSendFailed { .. } => K::WhatsAppSendFailed,
    };
    radiobox_voice::SkillFailure {
        kind,
        tool: err.tool(),
        message: err.message().to_string(),
        speak_error_on_failure: true,
        confirmation_tts: None,
        existing_error_tts: None,
    }
}

pub(crate) fn skill_failure_to_app_error(f: radiobox_voice::SkillFailure) -> AppError {
    use radiobox_voice::SkillFailureKind as K;
    let tool = f.tool;
    let message = f.message;
    match f.kind {
        K::Validation => AppError::Validation { tool, message },
        K::UnknownEntity => AppError::UnknownEntity {
            tool: tool.unwrap_or_default(),
            message,
        },
        K::ResolverUnreachable => AppError::ResolverUnreachable { tool, message },
        K::OllamaUnreachable => AppError::OllamaUnreachable { tool, message },
        K::ResolveFailed => AppError::ResolveFailed { tool, message },
        K::PlaybackFailed => AppError::PlaybackFailed { tool, message },
        K::Internal => AppError::Internal { tool, message },
        K::WhatsAppUnreachable => AppError::WhatsAppUnreachable { tool, message },
        K::WhatsAppSendFailed => AppError::WhatsAppSendFailed { tool, message },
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
    // The MCP discovery surface is exactly the aggregator's tool
    // union (`default_intent_tools`). `play_spotify` is included
    // there since the aggregator now exposes it as an ASR-degraded
    // safety net — see `feedback_add_play_spotify_to_aggregator`.
    Json(default_intent_tools())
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
            let result = crate::skills::bbc::execute_resolve_and_play(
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
            let result = crate::skills::bbc::execute_resolve_and_play(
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
            let result =
                crate::skills::bbc::execute_search(&state, &args.query, Some(args.heard_text))
                    .await?;
            Ok(ok(Some("search_bbc_sounds"), result))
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
        "play_spotify" => {
            #[derive(serde::Deserialize)]
            struct PlaySpotifyArgs {
                #[serde(default)]
                track: Option<String>,
                #[serde(default)]
                album: Option<String>,
                #[serde(default)]
                artist: Option<String>,
                #[serde(default)]
                playlist: Option<String>,
                #[serde(default)]
                genre: Option<String>,
                #[serde(default)]
                year: Option<String>,
                #[serde(default)]
                query: Option<String>,
                #[serde(default)]
                heard_text: String,
            }
            let args: PlaySpotifyArgs = serde_json::from_value(body)
                .map_err(|err| AppError::validation(Some(tool.clone()), err.to_string()))?;
            let q = crate::spotify::StructuredQuery {
                track: args.track,
                album: args.album,
                artist: args.artist,
                playlist: args.playlist,
                genre: args.genre,
                year: args.year,
                query: args.query,
            };
            if q.is_empty() {
                return Err(AppError::Validation {
                    tool: Some(tool.clone()),
                    message: "query is empty".to_string(),
                });
            }
            // Construct a fresh skill instance — cheap (two Arc clones)
            // and avoids exposing the skill_router's internal slot.
            let skill = crate::skills::SpotifySkill::new(
                state.spotify_client.clone(),
                state.current_provider.clone(),
            );
            let ctx = crate::skills::OrchestratorContext::new(state.clone());
            let outcome = skill
                .play_spotify_handler(&ctx, q, &args.heard_text)
                .await
                .map_err(skill_failure_to_app_error)?;
            Ok(ok(Some("play_spotify"), outcome.result))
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

        let utterance = radiobox_voice::Utterance::text(request.text);
        let ctx = crate::skills::OrchestratorContext::new(state.clone());
        let route_result = state.skill_router.route(&ctx, utterance).await;
        let crate::skills::RouteResult {
            skill_id,
            result,
            // route_path/picker_pick are not surfaced through /say's
            // activation record (this endpoint has no activations row),
            // but we destructure the struct so future additions don't
            // silently bypass the diagnostics here.
            route_path: _,
            picker_pick: _,
            picker_invalid_response: _,
            picker_kind: _,
        } = route_result;

        match result {
            Ok(outcome) => {
                recv_span.set_attr("skill", skill_id.to_string());
                recv_span.set_attr("via", outcome.via.as_str().to_string());
                // End-of-listen is state-aware. /say has no
                // /listening/start counterpart in the common path, so
                // this collapses to a no-op via the once-per-window
                // guard. If a watchdog-eligible window IS active (e.g.
                // a /say racing a leaked listen window), end_listen
                // ends it correctly: UserStopped survives, ListenDucked
                // resumes. Resume policy lives here — not in skills.
                crate::playback_intent::end_listen(&state, None).await;
                let mut result_value = outcome.result;
                if let Some(confirmation) = outcome.confirmation {
                    let tts = dispatch_confirmation(&state, &confirmation.text).await;
                    attach_tts_diagnostic(&mut result_value, tts);
                }
                maybe_speak_tts_fallback(&state, &mut result_value).await;
                let response = ok(outcome.tool.as_deref(), result_value).into_response();
                recv_span.end(true);
                response
            }
            Err(failure) => {
                let should_speak = failure.speak_error_on_failure;
                let (confirmation_tts, existing_error_tts) =
                    take_skill_failure_tts_diagnostics(&failure);
                let app_error = skill_failure_to_app_error(failure);
                recv_span.set_attr("outcome", app_error.kind().to_string());
                recv_span.end(false);
                voice_error_response_with_policy(
                    &state,
                    app_error,
                    confirmation_tts,
                    existing_error_tts,
                    should_speak,
                )
                .await
            }
        }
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
        let mut listen_token: Option<u64> = None;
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
                        None,
                        crate::activations::IntentVia::None,
                        None,
                        None,
                        crate::activations::Outcome::Error,
                        started_at,
                        Some(err_msg),
                        crate::skills::RoutePath::AggregatorFallthrough,
                        None,
                        false,
                        None,
                    ).await;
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
                        None,
                        crate::activations::IntentVia::None,
                        None,
                        None,
                        crate::activations::Outcome::Error,
                        started_at,
                        Some(err_msg),
                        crate::skills::RoutePath::AggregatorFallthrough,
                        None,
                        false,
                        None,
                    ).await;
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
                Some("listen_token") => {
                    // Optional — echoed back from the /listening/start
                    // response. When present, end_listen uses it to
                    // ignore stale-window races. Older satellite builds
                    // omit it; end_listen(None) matches the current
                    // window for backwards compatibility.
                    listen_token = String::from_utf8_lossy(&data).trim().parse().ok();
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
                    None,
                    crate::activations::IntentVia::None,
                    None,
                    None,
                    crate::activations::Outcome::Error,
                    started_at,
                    Some(err_msg.to_string()),
                    crate::skills::RoutePath::AggregatorFallthrough,
                    None,
                    false,
                    None,
                ).await;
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

        // ASR: transcribe (or fall back per config). The regex/dispatch
        // decision now lives inside the skills router — each closed-vocab
        // skill's `try_dispatch` runs its regex internally, and the LLM
        // aggregator fallthrough drives the LLM with the transcript text.
        //
        // For `source=wakeword`, the dispatched WAV begins ~1500 ms before
        // wake-detect (see preroll ring buffer in satellite/) so the wake
        // phrase is present in the audio. We strip the wake phrase from
        // the ASR transcript before LLM invocation per the
        // `speech-understanding` capability's wake-phrase-strip requirement.
        let (asr_info, utterance) = match try_asr_fast_path(&state, &bytes, turn_id).await {
                AsrOutcome::Transcribed(mut info) => {
                    let raw_transcript = info.transcript.clone();
                    let stripped = if source == "wakeword" {
                        match crate::wake_phrase::strip(
                            &raw_transcript,
                            &state.config.wake_phrase_strip_regex,
                        ) {
                            crate::wake_phrase::StripOutcome::Stripped(t) => Some(t),
                            crate::wake_phrase::StripOutcome::StrippedEmpty => {
                                tracing::info!(
                                    raw_transcript = %raw_transcript,
                                    "wake.stripped_empty: wake-phrase-only transcript — short-circuiting to late-boop"
                                );
                                if let Err(err) = crate::satellite_client::play_canned(
                                    state.config.as_ref(),
                                    "boop",
                                )
                                .await
                                {
                                    tracing::warn!(
                                        error = %err,
                                        "wake.stripped_empty: late-boop dispatch failed"
                                    );
                                }
                                // State-aware end-of-listen: UserStopped
                                // survives the wake-only/strip-empty path,
                                // so a user who said "Jarvis, stop"
                                // earlier does not have audio resurrected
                                // by an accidental re-wake. (Critic-flagged
                                // gap in §5 — the prior unconditional
                                // implicit unpause was bug #2 from the
                                // proposal in another guise.)
                                crate::playback_intent::end_listen(&state, None).await;
                                state.chime.restore_after_listen().await;
                                recv_span.set_attr("stripped_empty", true);
                                recv_span.end(true);
                                record_listen_activation(
                                    &state,
                                    turn_id,
                                    wav_for_record,
                                    Some(info),
                                    None,
                                    crate::activations::IntentVia::None,
                                    None,
                                    None,
                                    crate::activations::Outcome::Success,
                                    started_at,
                                    None,
                                    crate::skills::RoutePath::AggregatorFallthrough,
                                    None,
                                    false,
                                    None,
                                ).await;
                                return ok(None, json!({"stripped_empty": true}))
                                    .into_response();
                            }
                            crate::wake_phrase::StripOutcome::Missed => {
                                let preview: String =
                                    raw_transcript.chars().take(32).collect();
                                tracing::debug!(
                                    transcript_preview = %preview,
                                    "wake.strip_miss: regex did not match start of transcript; falling through unstripped"
                                );
                                None
                            }
                        }
                    } else {
                        None
                    };
                    let final_text = stripped.clone().unwrap_or_else(|| raw_transcript.clone());
                    tracing::info!(
                        source = %source,
                        raw_transcript = %raw_transcript,
                        stripped_transcript = %final_text,
                        stripped = stripped.is_some(),
                        "[listen] post-ASR transcript ready"
                    );
                    info.transcript = final_text.clone();
                    (
                        Some(info),
                        radiobox_voice::Utterance::text(final_text),
                    )
                }
                AsrOutcome::ServeError(response) => {
                    recv_span.end(false);
                    record_listen_activation(
                        &state,
                        turn_id,
                        wav_for_record,
                        None,
                        None,
                        crate::activations::IntentVia::None,
                        None,
                        None,
                        crate::activations::Outcome::Error,
                        started_at,
                        Some("asr unavailable".to_string()),
                        crate::skills::RoutePath::AggregatorFallthrough,
                        None,
                        false,
                        None,
                    ).await;
                    // Low-frequency error path: Piper synthesis avoids
                    // expanding the canned-ack asset set for a rare failure.
                    speak_error(&state, "Sorry, I couldn't hear you. Please try again in a moment.").await;
                    // ASR-down still must release the listen-window duck,
                    // or the watchdog has to wait 20s before audio
                    // recovers. (Critic-flagged: this path used to lack
                    // any unpause, a latent bug now made observable by
                    // the state machine.)
                    crate::playback_intent::end_listen(&state, None).await;
                    state.chime.restore_after_listen().await;
                    return response;
                }
                AsrOutcome::FallThroughText(text) => (
                    None,
                    radiobox_voice::Utterance::text(text),
                ),
            };

        let ctx = crate::skills::OrchestratorContext::new(state.clone());
        let route_result = state.skill_router.route(&ctx, utterance).await;
        let crate::skills::RouteResult {
            skill_id,
            result,
            route_path,
            picker_pick,
            picker_invalid_response,
            picker_kind,
        } = route_result;

        match result {
            Ok(outcome) => {
                recv_span.set_attr("skill", skill_id.to_string());
                recv_span.set_attr("via", outcome.via.as_str().to_string());
                recv_span.set_attr("route_path", route_path.as_str().to_string());
                // End-of-listen is state-aware: end_listen routes the
                // resume only on `ListenDucked`, leaving `UserStopped`
                // and `Idle` alone. Skills no longer carry an
                // `should_unpause_after` flag — resume policy lives
                // here. The `listen_token` from the multipart (when
                // present) provides stale-window protection against
                // back-to-back /listening/start races.
                crate::playback_intent::end_listen(&state, listen_token).await;
                // Unified-barge-in: restore the chime sink if
                // /listening/start ducked it. Independent of
                // PlaybackIntent — chime path doesn't transition the
                // state machine.
                state.chime.restore_after_listen().await;
                let mut result_value = outcome.result;
                // Speak the skill's structured confirmation (canned-WAV-first
                // with Piper fallback) when present, and attach the diagnostic
                // to the result envelope. Skills that drive TTS themselves
                // (now_playing, weather, bbc) set `confirmation: None` and
                // attach their own tts diagnostic; this branch only runs for
                // skills that return Confirmation::text(...) on the outcome
                // (e.g. playback_control's BBC skip refusal, restart refusals,
                // and live-restart success).
                if let Some(confirmation) = outcome.confirmation {
                    let tts = dispatch_confirmation(&state, &confirmation.text).await;
                    attach_tts_diagnostic(&mut result_value, tts);
                }
                maybe_speak_tts_fallback(&state, &mut result_value).await;
                let response = ok(outcome.tool.as_deref(), result_value).into_response();
                recv_span.end(true);
                record_listen_activation(
                    &state,
                    turn_id,
                    wav_for_record,
                    asr_info,
                    Some(skill_id),
                    intent_via_for_skill(outcome.via),
                    outcome.tool,
                    Some(outcome.activation_args),
                    outcome_for_status(response.status()),
                    started_at,
                    None,
                    route_path,
                    picker_pick,
                    picker_invalid_response,
                    picker_kind,
                ).await;
                response
            }
            Err(failure) => {
                let should_speak = failure.speak_error_on_failure
                    && !suppress_wakeword_no_toolcall_error_for_source(&source, &failure);
                let err_msg = failure.message.clone();
                let (confirmation_tts, existing_error_tts) =
                    take_skill_failure_tts_diagnostics(&failure);
                let app_error = skill_failure_to_app_error(failure);
                recv_span.set_attr("outcome", app_error.kind().to_string());
                recv_span.set_attr("route_path", route_path.as_str().to_string());
                recv_span.end(false);
                let response = finalize_listen_error(
                    &state,
                    app_error,
                    confirmation_tts,
                    existing_error_tts,
                    should_speak,
                )
                .await;
                record_listen_activation(
                    &state,
                    turn_id,
                    wav_for_record,
                    asr_info,
                    Some(skill_id),
                    crate::activations::IntentVia::None,
                    None,
                    None,
                    crate::activations::Outcome::Error,
                    started_at,
                    Some(err_msg),
                    route_path,
                    picker_pick,
                    picker_invalid_response,
                    picker_kind,
                ).await;
                response
            }
        }
    })
    .await
}

fn intent_via_for_skill(via: radiobox_voice::IntentVia) -> crate::activations::IntentVia {
    use radiobox_voice::IntentVia as V;
    match via {
        V::Regex => crate::activations::IntentVia::Regex,
        V::Llm => crate::activations::IntentVia::Llm,
        V::None => crate::activations::IntentVia::None,
    }
}

/// Wake-word-source-aware suppression for the post-router error path.
/// Mirrors `suppress_wakeword_no_toolcall_error_tts` from the legacy path:
/// when the LLM produced no tool call (e.g. gemma refused with prose) and
/// the request came from the wake-word satellite, swallow the error TTS so
/// the user doesn't hear "sorry, I cannot understand speech right now"
/// every time a non-command utterance reaches the orchestrator.
fn suppress_wakeword_no_toolcall_error_for_source(
    source: &str,
    failure: &radiobox_voice::SkillFailure,
) -> bool {
    source == "wakeword" && failure.message.to_lowercase().contains("did not pick any tool")
}

/// Decode the optional TTS diagnostic slots a skill may have attached to
/// its failure. Skills serialize `TtsDiagnostic` to a `serde_json::Value`
/// because the type lives in this crate; we round-trip it back here.
pub(crate) fn take_skill_failure_tts_diagnostics(
    failure: &radiobox_voice::SkillFailure,
) -> (Option<TtsDiagnostic>, Option<TtsDiagnostic>) {
    let confirmation = failure
        .confirmation_tts
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    let error = failure
        .existing_error_tts
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    (confirmation, error)
}

fn outcome_for_status(status: StatusCode) -> crate::activations::Outcome {
    if status.is_success() {
        crate::activations::Outcome::Success
    } else {
        crate::activations::Outcome::Error
    }
}

/// Build and submit an activation event. Fire-and-forget. No-op when the
/// writer is disabled or `wav` is `None` (e.g. capture opted out).
///
/// `skill` is the kebab-case id of the dispatching skill (e.g. `"timer"`,
/// `"playback-control"`, `"bbc"`). `None` is only used for pre-router
/// errors like multipart validation failures.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
async fn record_listen_activation(
    state: &Arc<ServerState>,
    turn_id: Uuid,
    wav: Option<Vec<u8>>,
    asr: Option<crate::activations::AsrInfo>,
    skill: Option<&'static str>,
    via: crate::activations::IntentVia,
    command: Option<String>,
    args: Option<Value>,
    outcome: crate::activations::Outcome,
    started_at: Instant,
    error: Option<String>,
    route_path: crate::skills::RoutePath,
    picker_pick: Option<String>,
    picker_invalid_response: bool,
    picker_kind: Option<crate::skills::PickerMechanism>,
) {
    if !state.activation_writer.enabled() {
        return;
    }
    let wav = match wav {
        Some(w) => w,
        None => return,
    };
    let current_provider = *state.current_provider.read().await;
    let event = crate::activations::ActivationEvent {
        turn_id,
        recorded_at: chrono::Utc::now(),
        wav,
        asr,
        intent: crate::activations::IntentInfo {
            skill: skill.unwrap_or("monolithic").to_string(),
            via,
            command,
            args,
        },
        outcome,
        total_ms: started_at.elapsed().as_millis() as u64,
        error,
        route_path,
        picker_pick,
        picker_invalid_response,
        picker_kind,
        current_provider,
    };
    state.activation_writer.record(event);
}

/// Outcome of the ASR step. The router (in `post_listen`) walks the skills
/// on the transcript text — the regex/LLM split lives inside each skill's
/// `try_dispatch`. ASR's job here is just to get a transcript (or decide
/// the fallback shape when transcription fails).
enum AsrOutcome {
    /// ASR succeeded — the transcript drives routing.
    Transcribed(crate::activations::AsrInfo),
    /// ASR failed under `RADIOBOX_ASR_FALLBACK=gemma_text` — route with a
    /// placeholder text.
    FallThroughText(String),
    /// ASR failed under `RADIOBOX_ASR_FALLBACK=error` — return this 5xx.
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

    let resp = state
        .asr
        .transcribe(wav, &turn_id.to_string(), cfg.asr_timeout_ms)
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
    AsrOutcome::Transcribed(asr_info)
}

/// Pure mapping from `RADIOBOX_ASR_FALLBACK` config to the dispatch outcome
/// when the ASR call itself failed (gRPC unreachable, timeout, server error).
/// Extracted so tests can lock the wiring without spinning up a server.
fn outcome_for_asr_error(fallback: AsrFallback, err: &AsrClientError) -> AsrOutcome {
    match fallback {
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
    //! Lock the ASR failure-fallback wiring. The regex/dispatch coverage
    //! that used to live here moved into the per-skill modules (each
    //! skill's `try_dispatch` is the regex surface now); this module
    //! retains only the ASR-error → AsrOutcome mapping that's the
    //! orchestrator's concern.
    use super::*;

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
    fn asr_failure_with_error_fallback_returns_serve_error() {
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
            AsrOutcome::Transcribed(_) => "Transcribed",
            AsrOutcome::FallThroughText(_) => "FallThroughText",
            AsrOutcome::ServeError(_) => "ServeError",
        }
    }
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
    // Unified-barge-in: when a chime is active, attenuate the chime sink
    // ~20 dB instead of pausing the resolver. The user's barge-in command
    // would otherwise be drowned out. The chime context override that
    // claims bare `stop` for chime silence is preserved (chime.silence()
    // path), so `hey jarvis stop` while a chime fires still silences the
    // chime via the existing handling — not via this branch.
    //
    // The chime branch does not arm the playback-intent watchdog: nothing
    // is paused on the playback side, so end-of-listen has no resume to
    // run. The chime-restore counterpart lives in `chime.restore_after_
    // listen()` and is independent of `PlaybackIntent`.
    if state.chime.is_active() {
        match crate::satellite_client::chime_duck(state.config.as_ref(), 20).await {
            Ok(ducked) => {
                if ducked {
                    state.chime.mark_ducked_for_listen();
                } else {
                    tracing::warn!(
                        "listening/start: chime was active but satellite reports no chime to duck"
                    );
                }
            }
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "listening/start: chime_duck failed; capture will proceed with chime at full volume"
                );
            }
        }
        return Ok(ok(
            Some("listening_start"),
            json!({
                "paused": false,
                "chime_ducked": true,
            }),
        ));
    }

    // Mint the per-window listen token and arm the watchdog backstop
    // BEFORE the actual pause call. The token feeds back to the satellite
    // in the response body so it can be echoed on `/listen` and
    // `/listening/cancel`. Arming up-front means a pause-call failure
    // (which we 5xx on for BBC) still has a watchdog to release the
    // duck if the satellite never POSTs.
    let token =
        state.listen_token_counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    *state.current_listen_token.write().await = Some(token);
    // PlaybackIntent transition only fires when prior was Playing —
    // Idle / UserStopped / ListenDucked are preserved so end_listen
    // routes correctly.
    let _ducked = crate::playback_intent::enter_listen_ducked(&state, token).await;
    arm_listen_watchdog(state.clone(), token);

    // Provider-aware barge-in: when Spotify owns playback, pause via
    // the Spotify Web API — the resolver only knows about BBC content
    // (mpv), so calling resolve::pause would be a no-op while the
    // Spotify Connect stream kept playing over the user's voice.
    // Pause failures are logged but don't fail /listening/start;
    // capture still runs.
    let provider = *state.current_provider.read().await;
    if provider == Provider::Spotify {
        let paused = match state.spotify_client.pause().await {
            Ok(()) => true,
            Err(err) => {
                tracing::warn!(
                    target: "spotify",
                    error = ?err,
                    "listening_start: spotify pause failed; capture proceeds with music at full volume"
                );
                false
            }
        };
        return Ok(ok(
            Some("listening_start"),
            json!({
                "paused": paused,
                "source": "spotify",
                "listen_token": token,
            }),
        ));
    }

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
            "listen_token": token,
        }),
    ))
}

/// Request body for `POST /listening/cancel`. The token is optional —
/// older satellite builds (or callers that didn't capture the
/// `/listening/start` response) may POST an empty `{}`, in which case the
/// orchestrator treats the cancel as referring to whatever window is
/// currently active. Per the playback-intent-state-machine spec.
#[derive(Debug, Default, serde::Deserialize)]
struct ListeningCancelRequest {
    #[serde(default)]
    token: Option<u64>,
}

async fn post_listening_cancel(
    State(state): State<Arc<ServerState>>,
    payload: Option<Json<ListeningCancelRequest>>,
) -> impl IntoResponse {
    let token = payload.and_then(|Json(body)| body.token);
    crate::playback_intent::end_listen(&state, token).await;
    // Chime-restore counterpart for the cancel path: if the listen
    // window was the chime-duck variant (no token armed), end_listen is
    // a no-op for PlaybackIntent but the chime sink still needs
    // restoring. Idempotent — safe to call when no duck is owed.
    state.chime.restore_after_listen().await;
    (StatusCode::OK, Json(json!({})))
}

/// Arm the per-listen-window watchdog. After
/// `config.listen_watchdog_ms`, if the listen window is still active
/// (`current_listen_token == Some(token)`), call `end_listen` to release
/// the duck. Stale firings (token mismatch — a later `/listening/start`
/// minted a new token, or another end path already cleared the active
/// window) are logged at DEBUG and exit without side effects. See
/// `openspec/changes/playback-intent-state-machine/design.md` D3 / D4.
fn arm_listen_watchdog(state: Arc<ServerState>, token: u64) {
    let watchdog_ms = state.config.listen_watchdog_ms;
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(watchdog_ms)).await;
        let current = *state.current_listen_token.read().await;
        if current == Some(token) {
            tracing::warn!(
                token,
                watchdog_ms,
                "listen_watchdog_fired; treating listen window as abandoned"
            );
            crate::playback_intent::end_listen(&state, Some(token)).await;
        } else {
            tracing::debug!(
                token,
                ?current,
                "listen_watchdog_stale; another end path already closed the window"
            );
        }
    });
}

pub(crate) async fn attempt_implicit_unpause(state: &Arc<ServerState>) {
    // Mirror the listening_start branch: if Spotify owns playback,
    // resume via the Spotify Web API. resolve::unpause would only
    // touch the resolver/mpv path and leave Spotify paused.
    let provider = *state.current_provider.read().await;
    if provider == Provider::Spotify {
        if let Err(err) = state.spotify_client.resume().await {
            tracing::warn!(
                target: "spotify",
                error = %err,
                "implicit unpause (spotify) failed; audio may remain paused"
            );
        }
        return;
    }
    if let Err(err) = resolve::unpause(state.config.as_ref()).await {
        tracing::warn!(error = %err, "implicit unpause failed; audio may remain paused");
    }
}

/// Speak the result's `tts_fallback_phrase` via Piper when no canned
/// WAV was emitted. voice-timers §5.5: timer commands at unusual
/// durations (e.g. 47-min) and `query_timer` ("4 minutes 5 seconds
/// remaining") fall back to live Piper synthesis. Mutates `result` to
/// attach the TTS diagnostic.
pub(crate) async fn maybe_speak_tts_fallback(state: &Arc<ServerState>, result: &mut Value) {
    let canned = result.get("canned_ack");
    let phrase = result.get("tts_fallback_phrase").and_then(Value::as_str);
    let needs_piper = matches!(canned, Some(Value::Null) | None) && phrase.is_some();
    if !needs_piper {
        return;
    }
    let text = phrase.unwrap().to_string();
    let tts = dispatch_confirmation(state, &text).await;
    attach_tts_diagnostic(result, tts);
}

// Early `/listen` failures still need to release any prior
// `/listening/start` pause — but only if the prior state was
// `ListenDucked`. After "Jarvis, stop", a transient error on the next
// turn must not resurrect the audio the user just turned off; the
// PlaybackIntent state machine enforces that.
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
    crate::playback_intent::end_listen(state, None).await;
    // Unified-barge-in: same chime-restore policy on the error path.
    state.chime.restore_after_listen().await;
    response
}

pub(crate) async fn execute_playback_control(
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
        // Next/Previous are provider-aware: Spotify→API skip; BBC→graceful
        // refusal. Route via the same logic used by the voice path.
        action @ (PlaybackControlRequestAction::Next | PlaybackControlRequestAction::Previous) => {
            let action_name = match action {
                PlaybackControlRequestAction::Next => "next",
                PlaybackControlRequestAction::Previous => "previous",
                _ => unreachable!(),
            };
            let provider = *state.current_provider.read().await;
            return Ok(dispatch_skip_mcp(state, action, action_name, provider).await?);
        }
        // Restart is provider- and content-kind-aware: Spotify→seek 0;
        // BBC on-demand→resolver seek 0; BBC live→schedule lookup + relative
        // seek. Routes via the same logic as the voice path.
        PlaybackControlRequestAction::Restart => {
            let provider = *state.current_provider.read().await;
            return Ok(dispatch_restart_mcp(state, provider).await?);
        }
        // Volume: provider-aware. Spotify → read-modify-write with mutex;
        // BBC → POST /volume/host with ±10 delta.
        action @ (PlaybackControlRequestAction::VolumeUp | PlaybackControlRequestAction::VolumeDown) => {
            let action_name = match action {
                PlaybackControlRequestAction::VolumeUp => "volume_up",
                PlaybackControlRequestAction::VolumeDown => "volume_down",
                _ => unreachable!(),
            };
            let delta: i32 = if matches!(action, PlaybackControlRequestAction::VolumeUp) { 10 } else { -10 };
            let provider = *state.current_provider.read().await;
            return Ok(dispatch_volume_mcp(state, action_name, delta, provider).await?);
        }
    };

    let mut current = state.last_playback.write().await;
    update_state_from_envelope(&mut current, &envelope);
    Ok(serde_json::to_value(envelope).expect("envelope should serialize"))
}

/// Provider-aware MCP dispatch for Next/Previous actions.
///
/// Mirrors the logic in `dispatch_skip` (skills/playback_control.rs) but
/// returns a plain `Value` envelope that `execute_playback_control` can
/// return directly — no `SkillOutcome` wrapper needed for the MCP path.
async fn dispatch_skip_mcp(
    state: &Arc<ServerState>,
    action: PlaybackControlRequestAction,
    action_name: &'static str,
    provider: Provider,
) -> Result<Value, AppError> {
    match provider {
        Provider::Bbc => {
            // BBC live radio has no skip concept — graceful refusal.
            Ok(json!({
                "action": action_name,
                "status": "not_supported_for_provider",
                "provider": "bbc",
            }))
        }
        Provider::Spotify => {
            if let Some(reason) = state.spotify_client.is_degraded().await {
                return Err(AppError::PlaybackFailed {
                    tool: Some("playback_control".to_string()),
                    message: format!("spotify_unauthorised: {reason}"),
                });
            }
            let result = match action {
                PlaybackControlRequestAction::Next => state.spotify_client.next().await,
                PlaybackControlRequestAction::Previous => state.spotify_client.previous().await,
                _ => unreachable!(),
            };
            match result {
                Ok(()) => Ok(json!({
                    "action": action_name,
                    "provider": "spotify",
                })),
                Err(SpotifyError::NoActiveSession) => Err(AppError::PlaybackFailed {
                    tool: Some("playback_control".to_string()),
                    message: "spotify_no_active_session: no active playback session".to_string(),
                }),
                Err(err) => Err(AppError::PlaybackFailed {
                    tool: Some("playback_control".to_string()),
                    message: format!("spotify_skip_failed: {err}"),
                }),
            }
        }
    }
}

/// Provider- and content-kind-aware MCP dispatch for Restart.
///
/// Mirrors the voice path's `dispatch_restart` (skills/playback_control.rs)
/// but returns a plain `Value` envelope. Spoken confirmations are dropped on
/// the MCP path — only the structured `result` JSON is surfaced.
async fn dispatch_restart_mcp(state: &Arc<ServerState>, provider: Provider) -> Result<Value, AppError> {
    match provider {
        Provider::Spotify => {
            if let Some(reason) = state.spotify_client.is_degraded().await {
                return Err(AppError::PlaybackFailed {
                    tool: Some("playback_control".to_string()),
                    message: format!("spotify_unauthorised: {reason}"),
                });
            }
            match state.spotify_client.restart_track().await {
                Ok(()) => Ok(json!({ "action": "restart", "provider": "spotify" })),
                Err(SpotifyError::NoActiveSession) => Err(AppError::PlaybackFailed {
                    tool: Some("playback_control".to_string()),
                    message: "spotify_no_active_session: no active playback session".to_string(),
                }),
                Err(err) => Err(AppError::PlaybackFailed {
                    tool: Some("playback_control".to_string()),
                    message: format!("spotify_restart_failed: {err}"),
                }),
            }
        }
        Provider::Bbc => {
            // Read resolver state to decide live vs on-demand vs idle.
            let resolver_state = match crate::resolve::playback_state(&state.config).await {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(target: "playback_control", error = %err, "resolver state fetch failed during MCP restart");
                    return Ok(json!({
                        "action": "restart",
                        "status": "resolver_unavailable",
                    }));
                }
            };
            let state_str = resolver_state.get("state").and_then(|v| v.as_str()).unwrap_or("idle");
            if matches!(state_str, "idle" | "stopped") {
                return Ok(json!({ "action": "restart", "status": "nothing_playing" }));
            }
            let station_id = resolver_state
                .get("stationId")
                .and_then(|v| v.as_str())
                .map(String::from);

            if station_id.is_none() {
                // BBC on-demand → absolute seek to 0.
                use crate::resolve::{seek, SeekMode, SeekOutcome};
                return match seek(&state.config, 0, SeekMode::Absolute).await {
                    Ok(SeekOutcome::Ok { .. }) => Ok(json!({
                        "action": "restart",
                        "provider": "bbc",
                        "kind": "on_demand",
                    })),
                    Ok(SeekOutcome::NoActivePlayback) => {
                        Ok(json!({ "action": "restart", "status": "nothing_playing" }))
                    }
                    Ok(SeekOutcome::OutOfBuffer { .. }) => Ok(json!({
                        "action": "restart",
                        "status": "seek_failed",
                        "provider": "bbc",
                        "kind": "on_demand",
                    })),
                    Err(err) => Err(AppError::PlaybackFailed {
                        tool: Some("playback_control".to_string()),
                        message: format!("resolver_seek_failed: {err}"),
                    }),
                };
            }

            // BBC live → schedule lookup + relative seek.
            let station_pid = station_id.unwrap();
            let now = chrono::Utc::now();
            let today = now.date_naive();
            let cached = {
                let cache = state.schedule_cache.read().await;
                cache.get(&station_pid, today)
            };
            let sched = match cached {
                Some(s) => s,
                None => match crate::resolve::schedule(&state.config, &station_pid, today).await {
                    Ok(s) => {
                        let mut cache = state.schedule_cache.write().await;
                        cache.insert(station_pid.clone(), today, s.clone());
                        s
                    }
                    Err(_) => {
                        return Ok(json!({
                            "action": "restart",
                            "status": "schedule_unavailable",
                            "provider": "bbc",
                            "kind": "live",
                        }));
                    }
                },
            };
            // Identify the currently airing programme. If today's schedule has
            // no match, fall back to yesterday's schedule — handles BBC programmes
            // spanning midnight UTC (e.g. started 23:30, ends 00:30).
            let current = sched
                .programmes
                .iter()
                .find(|p| p.start_time <= now && now < p.end_time);
            let programme = match current {
                Some(p) => p.clone(),
                None => {
                    let yesterday = today.pred_opt().unwrap_or(today);
                    let cached_yesterday = {
                        let cache = state.schedule_cache.read().await;
                        cache.get(&station_pid, yesterday)
                    };
                    let yesterday_sched = match cached_yesterday {
                        Some(s) => s,
                        None => match crate::resolve::schedule(&state.config, &station_pid, yesterday).await {
                            Ok(s) => {
                                let mut cache = state.schedule_cache.write().await;
                                cache.insert(station_pid.clone(), yesterday, s.clone());
                                s
                            }
                            Err(_) => {
                                return Ok(json!({
                                    "action": "restart",
                                    "status": "schedule_unavailable",
                                    "provider": "bbc",
                                    "kind": "live",
                                }));
                            }
                        },
                    };
                    match yesterday_sched
                        .programmes
                        .iter()
                        .find(|p| p.start_time <= now && now < p.end_time)
                    {
                        Some(p) => p.clone(),
                        None => {
                            return Ok(json!({
                                "action": "restart",
                                "status": "schedule_unavailable",
                                "provider": "bbc",
                                "kind": "live",
                            }));
                        }
                    }
                }
            };
            let delta_s = (now - programme.start_time).num_seconds().max(0) as u32;
            let programme_title = programme.title.clone();
            use crate::resolve::{seek, SeekMode, SeekOutcome};
            match seek(&state.config, delta_s, SeekMode::RelativeBackFromLive).await {
                Ok(SeekOutcome::Ok { rewound_s, .. }) => Ok(json!({
                    "action": "restart",
                    "provider": "bbc",
                    "kind": "live",
                    "rewound_s": rewound_s.unwrap_or(delta_s),
                    "programme_title": programme_title,
                })),
                Ok(SeekOutcome::OutOfBuffer { .. }) => Ok(json!({
                    "action": "restart",
                    "status": "rewind_out_of_buffer",
                    "provider": "bbc",
                    "kind": "live",
                })),
                Ok(SeekOutcome::NoActivePlayback) => {
                    Ok(json!({ "action": "restart", "status": "nothing_playing" }))
                }
                Err(err) => Err(AppError::PlaybackFailed {
                    tool: Some("playback_control".to_string()),
                    message: format!("resolver_seek_failed: {err}"),
                }),
            }
        }
    }
}

/// MCP dispatch for VolumeUp/VolumeDown. Per §D9 both providers route to
/// the host ALSA mixer via resolver `/volume/host`; envelope reports the
/// caller's `current_provider` for visibility but the underlying call is
/// the same.
async fn dispatch_volume_mcp(
    state: &Arc<ServerState>,
    action_name: &'static str,
    delta: i32,
    provider: Provider,
) -> Result<Value, AppError> {
    let provider_name = match provider {
        Provider::Spotify => "spotify",
        Provider::Bbc => "bbc",
    };
    match crate::resolve::host_volume(&state.config, delta).await {
        Ok(result) => Ok(json!({
            "action": action_name,
            "provider": provider_name,
            "volume_percent": result.volume_percent,
            "clamped": result.clamped,
        })),
        Err(err) => Err(AppError::PlaybackFailed {
            tool: Some("playback_control".to_string()),
            message: format!("resolver_volume_failed: {err}"),
        }),
    }
}

/// Normalize an item, validate the configured group JID is set, and POST to
/// the WhatsApp bridge. Returns the JSON `result` payload on success; maps
/// bridge errors per design.md D10.
pub(crate) async fn execute_add_to_shopping_list(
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

pub(crate) async fn voice_error_response_with_policy(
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

pub(crate) fn spoken_error_message(error: &AppError) -> &'static str {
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

pub(crate) fn map_resolver_error_for_skill(
    tool: &str,
    message: String,
) -> radiobox_voice::SkillFailure {
    let err = map_resolver_error(Some(tool.to_string()), message);
    app_error_to_skill_failure(err)
}

pub(crate) fn map_resolver_error(tool: Option<String>, message: String) -> AppError {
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

