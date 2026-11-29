use std::sync::Arc;

use axum::extract::State;
use axum::response::IntoResponse;
use axum::Json;
use radiobox_common::skill_prompts::{default_intent_tools, mcp_only_tools};
use serde_json::Value;

use crate::health::{
    dependency_health, dependency_health_tts, dependency_health_whatsapp, DependencyKey,
};
use crate::server::{
    A10Health, HealthResponse, OrchestratorHealth, RankerHealth, ServerState, SpotifyHealth,
    ToolCallHealth,
};
use crate::skills::now_playing::{bbc_now_playing, spotify_now_playing};
use crate::spotify::{Provider, SpotifyError};

use super::errors::{map_resolver_error, AppError};
use super::ok;

pub(super) async fn get_tool_schemas() -> Json<Vec<Value>> {
    // The MCP discovery surface advertises exactly the tools this
    // orchestrator can RUN (`http::tools::handled_tool_names`) — a subset of
    // the aggregator's tool union (`default_intent_tools`), which also carries
    // the timer/weather/maths/waste/lights/help tools that only the voice
    // bridge dispatches. Advertising those here promised a `POST
    // /mcp/tools/<name>` handler that answers "unknown MCP tool"; see
    // `.scratch/archive/mcp-tool-handler-parity/01-non-bbc-tools-have-no-post-handler.md`
    // (option 2, decided 2026-09-21).
    //
    // This FILTERS the shared union; it never re-serialises or copies a
    // definition, so every served schema stays byte-identical to the shared
    // module's and the union's order is preserved. `play_spotify` is part of
    // the union (ASR-degraded safety net) and has a handler, so it stays.
    //
    // `mcp_only_tools` (the `search_spotify` replay diagnostic) follows the
    // union: served here, never shipped to the voice model.
    let handled = super::tools::handled_tool_names();
    Json(
        default_intent_tools()
            .into_iter()
            .chain(mcp_only_tools())
            .filter(|tool| {
                tool["function"]["name"]
                    .as_str()
                    .is_some_and(|name| handled.contains(&name))
            })
            .collect(),
    )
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

    // Same cached-only read, same background task: one probe tick fills both
    // blocks. Never a call from here — see the comment above.
    let tool_call: ToolCallHealth = state.tool_call_probe.snapshot().await.into();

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
        tool_call,
        a10,
    })
}

pub(super) async fn get_now_playing(
    State(state): State<Arc<ServerState>>,
) -> Result<impl IntoResponse, AppError> {
    if state.playback.current_provider().await == Provider::Spotify {
        let result = spotify_now_playing(&state)
            .await
            .map_err(now_playing_spotify_error)?;
        return Ok(ok(Some("now_playing"), result).into_response());
    }
    let current = bbc_now_playing(&state)
        .await
        .map_err(|err| map_resolver_error(Some("now_playing".to_string()), err))?;
    Ok(ok(Some("now_playing"), current).into_response())
}

/// A Spotify failure on `GET /mcp/tools/now_playing` is a typed error, never
/// an idle answer: degraded → 503 `spotify_unauthorised`; 5xx, transport or
/// parse failure → 503 `spotify_unreachable`; any other rejection → 502
/// `spotify_play_failed` (the same kinds `play_spotify` uses).
fn now_playing_spotify_error(err: SpotifyError) -> AppError {
    let tool = Some("now_playing".to_string());
    let message = err.to_string();
    match err {
        SpotifyError::Degraded { .. } => AppError::SpotifyUnauthorised { tool, message },
        SpotifyError::Unreachable(_) | SpotifyError::TransferFailed { .. } => {
            AppError::SpotifyUnreachable { tool, message }
        }
        _ => AppError::SpotifyPlayFailed { tool, message },
    }
}
