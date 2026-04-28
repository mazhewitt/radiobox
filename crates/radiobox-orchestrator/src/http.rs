use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use radiobox_common::tool_schemas::{
    tool_definitions, PlaybackControlArgs, PlaybackControlRequestAction, PlayLiveRadioArgs,
    PlayPodcastArgs, PlayProgrammeArgs, SearchBbcSoundsArgs,
};
use radiobox_common::types::{ContentType, ResolvedContent, Tier};
use radiobox_voice::{Input, ResolvedCommand, ResolvedPlayable, VoiceConfig, VoiceError};
use serde::Serialize;
use serde_json::{json, Value};

use crate::playback::{self, PlaybackTarget};
use crate::server::{
    now_rfc3339, CachedDependencyHealth, DependencyHealth, HealthResponse, NowPlayingState,
    OrchestratorHealth, ServerState,
};
use crate::resolve;

pub fn router(state: Arc<ServerState>) -> Router {
    Router::new()
        .route("/health", get(get_health))
        .route("/mcp/tools", get(get_tool_schemas))
        .route("/mcp/tools/now_playing", get(get_now_playing))
        .route("/mcp/tools/:tool", post(post_tool))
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
    Validation { tool: Option<String>, message: String },
    UnknownEntity { tool: String, message: String },
    ResolverUnreachable { tool: Option<String>, message: String },
    OllamaUnreachable { tool: Option<String>, message: String },
    ResolveFailed { tool: Option<String>, message: String },
    PlaybackFailed { tool: Option<String>, message: String },
    Internal { tool: Option<String>, message: String },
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

    Json(HealthResponse {
        orchestrator: OrchestratorHealth {
            running: true,
            version: state.version.to_string(),
            started_at: state.started_at.clone(),
        },
        ollama,
        resolver,
    })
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

async fn get_now_playing(State(state): State<Arc<ServerState>>) -> Result<impl IntoResponse, AppError> {
    let mut current = state.last_playback.read().await.clone();

    if matches!(current.tier.as_deref(), Some("tier3")) || current.state == "browser" {
        if let Ok(browser_state) = resolve::playback_state(state.config.as_ref()).await {
            merge_browser_state(&mut current, browser_state);
        }
    }

    Ok(ok(Some("now_playing"), current))
}

#[derive(serde::Deserialize)]
struct SayRequest {
    text: String,
}

async fn post_say(
    State(state): State<Arc<ServerState>>,
    payload: Result<Json<SayRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<impl IntoResponse, AppError> {
    let request = payload.map_err(|err| AppError::validation(None, err.body_text()))?.0;
    let voice_cfg = VoiceConfig::default();
    let resolved = radiobox_voice::intent(Input::Text(request.text), &voice_cfg)
        .await
        .map_err(|err| map_voice_error(err, None))?;
    let tool = resolved_tool_name(&resolved);
    let result = execute_resolved_command(&state, &resolved).await?;
    Ok(ok(Some(tool), result))
}

async fn post_listen(
    State(state): State<Arc<ServerState>>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, AppError> {
    let mut bytes = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|err| AppError::validation(None, err.to_string()))?
    {
        let data = field
            .bytes()
            .await
            .map_err(|err| AppError::validation(None, err.to_string()))?;
        bytes = Some(data.to_vec());
        break;
    }

    let bytes = bytes.ok_or_else(|| AppError::validation(None, "multipart body must include a WAV file"))?;

    let voice_cfg = VoiceConfig::default();
    let resolved = radiobox_voice::intent(Input::Audio(bytes), &voice_cfg)
        .await
        .map_err(|err| map_voice_error(err, None))?;
    let tool = resolved_tool_name(&resolved);
    let result = execute_resolved_command(&state, &resolved).await?;
    Ok(ok(Some(tool), result))
}

async fn post_voice_warmup(State(_state): State<Arc<ServerState>>) -> Result<impl IntoResponse, AppError> {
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

async fn execute_resolve_and_play(
    state: &Arc<ServerState>,
    tool: &str,
    content_type: ContentType,
    name: &str,
    heard_text: Option<String>,
) -> Result<Value, AppError> {
    let resolved = resolve::resolve(state.config.as_ref(), content_type.clone(), name)
        .await
        .map_err(|err| map_resolve_error(tool, err))?;

    playback::play(state.config.as_ref(), &resolved)
        .await
        .map_err(|err| map_playback_error(tool, err.to_string()))?;

    record_resolved_playback(state, tool, &resolved).await;

    Ok(json!({
        "heard_text": heard_text,
        "title": resolved.title,
        "tier": tier_name(resolved.tier),
        "stream_url": empty_string_to_none(&resolved.stream_url),
        "playback_target": playback_target_name(state.config.playback_target),
        "playback_status": "ok",
        "station_id": (content_type == ContentType::LiveRadio).then_some(name),
        "podcast_id": (content_type == ContentType::Podcast).then_some(name),
        "programme": (content_type == ContentType::OnDemand).then_some(name),
    }))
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
                .map_err(|err| map_resolver_error(Some("search_bbc_sounds".to_string()), err.to_string()))?;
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
                        message: format!("unsupported playback_control action in slice 5: {other:?}"),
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
            let current = state.last_playback.read().await.clone();
            Ok(serde_json::to_value(current).expect("now playing state should serialize"))
        }
    }
}

async fn execute_playback_control(
    state: &Arc<ServerState>,
    action: PlaybackControlRequestAction,
) -> Result<Value, AppError> {
    if matches!(state.last_playback.read().await.tier.as_deref(), Some("tier3")) {
        let action_name = match action {
            PlaybackControlRequestAction::Pause => "pause",
            PlaybackControlRequestAction::Resume => "resume",
            PlaybackControlRequestAction::Stop => "stop",
        };
        let result = resolve::playback_control(state.config.as_ref(), action_name)
            .await
            .map_err(|error| {
                map_resolver_error(Some("playback_control".to_string()), error.to_string())
            })?;
        let mut current = state.last_playback.write().await;
        merge_browser_state(&mut current, result.clone());
        return Ok(result);
    }

    match state.config.playback_target {
        PlaybackTarget::DryRun => {
            let mut current = state.last_playback.write().await;
            current.state = match action {
                PlaybackControlRequestAction::Pause => "paused".to_string(),
                PlaybackControlRequestAction::Resume => "playing".to_string(),
                PlaybackControlRequestAction::Stop => "stopped".to_string(),
            };
            Ok(serde_json::to_value(current.clone()).expect("dry-run state should serialize"))
        }
        PlaybackTarget::VmMpv => Err(AppError::PlaybackFailed {
            tool: Some("playback_control".to_string()),
            message: "playback_control is not yet wired for vm mpv playback".to_string(),
        }),
        PlaybackTarget::LocalMpv => Err(AppError::PlaybackFailed {
            tool: Some("playback_control".to_string()),
            message: "playback_control is not available from the VM-resident orchestrator for local mpv".to_string(),
        }),
    }
}

async fn record_resolved_playback(state: &Arc<ServerState>, tool: &str, resolved: &ResolvedContent) {
    let mut current = state.last_playback.write().await;
    current.state = if matches!(resolved.tier, Tier::Browser) {
        "browser".to_string()
    } else {
        "playing".to_string()
    };
    current.source = if resolved.stream_url.is_empty() {
        None
    } else {
        Some(resolved.stream_url.clone())
    };
    current.tool = Some(tool.to_string());
    current.title = Some(resolved.title.clone());
    current.tier = Some(tier_name(resolved.tier).to_string());
    current.playback_target = Some(playback_target_name(state.config.playback_target).to_string());
}

fn merge_browser_state(current: &mut NowPlayingState, browser_state: Value) {
    if let Some(state) = browser_state.get("state").and_then(Value::as_str) {
        current.state = state.to_string();
    }
    current.media_time = browser_state.get("mediaTime").and_then(Value::as_f64);
    current.duration = browser_state.get("duration").and_then(Value::as_f64);
    current.source = browser_state
        .get("source")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .or_else(|| current.source.clone());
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
    let base_url = std::env::var("OLLAMA_BASE_URL").unwrap_or_else(|_| "http://localhost:11434".to_string());
    let url = format!("{}/api/tags", base_url.trim_end_matches('/'));
    match state.client.get(&url).send().await {
        Ok(resp) => DependencyHealth {
            reachable: resp.status().is_success(),
            base_url,
            last_check: now_rfc3339(),
            reason: (!resp.status().is_success()).then(|| format!("HTTP {}", resp.status())),
        },
        Err(err) => DependencyHealth {
            reachable: false,
            base_url,
            last_check: now_rfc3339(),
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
            reason: (!resp.status().is_success()).then(|| format!("HTTP {}", resp.status())),
        },
        Err(err) => DependencyHealth {
            reachable: false,
            base_url,
            last_check: now_rfc3339(),
            reason: Some(err.to_string()),
        },
    }
}

fn map_voice_error(err: anyhow::Error, tool: Option<String>) -> AppError {
    if let Some(voice_error) = err.downcast_ref::<VoiceError>() {
        return match voice_error {
            VoiceError::OllamaUnreachable { .. } => AppError::OllamaUnreachable {
                tool,
                message: voice_error.to_string(),
            },
            VoiceError::UnresolvedEntity { .. } => AppError::UnknownEntity {
                tool: tool.unwrap_or_else(|| "voice".to_string()),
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
        ResolverError::ResolverUnreachable(message) | ResolverError::VpnUnavailable(message) | ResolverError::BrowserUnavailable(message) => {
            AppError::ResolverUnreachable {
                tool: Some(tool.to_string()),
                message,
            }
        }
        ResolverError::TierExhausted { message, tried } => AppError::ResolveFailed {
            tool: Some(tool.to_string()),
            message: if tried.is_empty() { message } else { format!("{message} (tried: {})", tried.join(", ")) },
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

fn map_playback_error(tool: &str, message: String) -> AppError {
    if looks_unreachable(&message) {
        return AppError::ResolverUnreachable {
            tool: Some(tool.to_string()),
            message,
        };
    }
    AppError::PlaybackFailed {
        tool: Some(tool.to_string()),
        message,
    }
}

fn map_resolver_error(tool: Option<String>, message: String) -> AppError {
    if looks_unreachable(&message) {
        return AppError::ResolverUnreachable { tool, message };
    }
    AppError::ResolveFailed { tool, message }
}

fn looks_unreachable(message: &str) -> bool {
    ["Connection refused", "dns error", "tcp connect error", "operation timed out", "error sending request"]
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

fn tier_name(tier: Tier) -> &'static str {
    match tier {
        Tier::Rss => "tier1",
        Tier::BbcApi => "tier2",
        Tier::Browser => "tier3",
    }
}

fn playback_target_name(target: PlaybackTarget) -> &'static str {
    match target {
        PlaybackTarget::LocalMpv => "local_mpv",
        PlaybackTarget::VmMpv => "vm_mpv",
        PlaybackTarget::DryRun => "dry_run",
    }
}

fn empty_string_to_none(value: &str) -> Option<&str> {
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use std::sync::{Mutex, OnceLock};
    use tower::util::ServiceExt;

    use crate::config::Config;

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
            playback_target: PlaybackTarget::DryRun,
        }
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

        let boundary = "radiobox-boundary";
        let multipart_body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfakeWAVE\r\n--{boundary}--\r\n"
        );

        let listen_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/listen")
                    .header(
                        "content-type",
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(multipart_body))
                    .expect("listen request"),
            )
            .await
            .expect("listen response");

        assert_eq!(listen_response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let listen_body = to_bytes(listen_response.into_body(), usize::MAX)
            .await
            .expect("listen body bytes");
        let listen_json: Value = serde_json::from_slice(&listen_body).expect("listen JSON");
        assert_eq!(listen_json["ok"], Value::Bool(false));
        assert_eq!(listen_json["error"]["kind"], Value::String("ollama_unreachable".to_string()));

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
}