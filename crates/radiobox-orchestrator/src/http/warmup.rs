use std::sync::Arc;

use axum::extract::State;
use axum::response::IntoResponse;
use radiobox_voice::VoiceConfig;
use serde_json::json;

use crate::server::ServerState;

use super::errors::{map_voice_error, AppError};
use super::ok;

pub(super) async fn post_voice_warmup(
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
