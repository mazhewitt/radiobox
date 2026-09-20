use std::sync::Arc;

use axum::extract::State;
use axum::response::IntoResponse;
use axum::Json;
use radiobox_common::skill_prompts::default_intent_tools;
use serde_json::Value;

use crate::health::{
    dependency_health, dependency_health_tts, dependency_health_whatsapp, DependencyKey,
};
use crate::resolve;
use crate::server::{
    A10Health, HealthResponse, OrchestratorHealth, RankerHealth, ServerState, SpotifyHealth,
};

use super::errors::{map_resolver_error, AppError};
use super::ok;

pub(super) async fn get_tool_schemas() -> Json<Vec<Value>> {
    // The MCP discovery surface is exactly the aggregator's tool
    // union (`default_intent_tools`). `play_spotify` is included
    // there since the aggregator now exposes it as an ASR-degraded
    // safety net — see `feedback_add_play_spotify_to_aggregator`.
    Json(default_intent_tools())
}

pub(super) async fn get_health(State(state): State<Arc<ServerState>>) -> Json<HealthResponse> {
    eprintln!("[health] check requested — 11.3 smoke marker");
    // Probe the four dependencies concurrently, not serially. The Quadlet
    // HealthCmd now wires /health to HealthOnFailure=kill, so /health latency is
    // liveness-critical: a serial sum of per-dependency timeouts (each ~5s on a
    // wedged-but-listening dependency) could exceed the probe's `--max-time 10`
    // and false-kill a perfectly alive orchestrator. join! bounds the worst case
    // to a single probe's timeout. No cache lock is held across an await in the
    // dependency_health_* helpers, so concurrent access is safe.
    let (ollama, resolver, tts, whatsapp) = tokio::join!(
        dependency_health(&state, DependencyKey::Ollama),
        dependency_health(&state, DependencyKey::Resolver),
        dependency_health_tts(&state),
        dependency_health_whatsapp(&state),
    );

    // In-memory mutex read — doesn't join the network probes above and adds
    // no meaningful latency to the liveness-critical path.
    let (spotify_configured, spotify_reason) = state.spotify_client.health_snapshot().await;

    // Cached-only read, exactly like the Spotify snapshot above. The ranker
    // probe is a multi-second LLM call, so it runs on its own background
    // schedule (`ranker_probe::run_ranker_probe`) and /health reports only
    // its last outcome — never awaiting a probe here, and never issuing
    // network I/O of its own. Inlining the call (even behind a query param)
    // would put an unbounded-in-practice operation on the path that drives
    // Quadlet `HealthOnFailure=kill` with a 10s budget.
    let ranker: RankerHealth = state.ranker_probe.snapshot().await.into();

    // Same deal: an in-memory counter maintained by the EQ applies, never a
    // probe issued from here. Informational only — see `A10Health`.
    let a10: A10Health = state.a10_state.snapshot().await;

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
        spotify: SpotifyHealth {
            configured: spotify_configured,
            degraded: spotify_reason.is_some(),
            reason: spotify_reason,
        },
        ranker,
        a10,
    })
}

pub(super) async fn get_now_playing(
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
