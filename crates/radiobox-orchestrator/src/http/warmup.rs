use std::sync::Arc;

use axum::extract::State;
use axum::response::IntoResponse;
use radiobox_voice::VoiceConfig;
use serde_json::json;

use crate::server::ServerState;

use super::errors::{map_voice_error, AppError};
use super::ok;

pub(super) async fn post_voice_warmup(
    State(state): State<Arc<ServerState>>,
) -> Result<impl IntoResponse, AppError> {
    let voice_cfg = VoiceConfig::default();
    let started = std::time::Instant::now();
    // Same warm as the background tick: prefill the aggregator prefix so
    // the next fallthrough turn is served from Ollama's prefix cache.
    radiobox_voice::ollama::warmup_prefix(&voice_cfg, &state.aggregator_warm_prefix)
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
