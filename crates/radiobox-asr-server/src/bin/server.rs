use std::env;
use std::net::SocketAddr;

use anyhow::{Context, Result};
use radiobox_asr_server::{AsrServer, AsrService, DEFAULT_MODEL_ID};
use tonic::transport::Server;
use tracing::info;
use tracing_subscriber::EnvFilter;

const DEFAULT_BIND_ADDR: &str = "0.0.0.0:8645";

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let bind_addr_str =
        env::var("RADIOBOX_ASR_BIND_ADDR").unwrap_or_else(|_| DEFAULT_BIND_ADDR.into());
    let bind_addr: SocketAddr = bind_addr_str.parse().with_context(|| {
        format!("RADIOBOX_ASR_BIND_ADDR is not a valid socket addr: {bind_addr_str}")
    })?;
    let model_path = env::var("RADIOBOX_ASR_MODEL_PATH").context(
        "RADIOBOX_ASR_MODEL_PATH must be set to a ggml whisper model file (e.g. ggml-base.en.bin)",
    )?;
    let model_id = env::var("RADIOBOX_ASR_MODEL_ID").unwrap_or_else(|_| DEFAULT_MODEL_ID.into());
    let initial_prompt = env::var("RADIOBOX_ASR_INITIAL_PROMPT").ok();

    let service =
        AsrService::load(&model_path, &model_id, initial_prompt).context("load whisper model")?;

    info!(
        bind_addr = %bind_addr,
        model_id = %model_id,
        model_path = %model_path,
        "radiobox-asr-server listening"
    );

    Server::builder()
        .add_service(AsrServer::new(service))
        .serve(bind_addr)
        .await
        .context("tonic server exited with error")?;

    Ok(())
}
