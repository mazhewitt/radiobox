mod downmix;
mod output;
mod reader;

use anyhow::Result;
use tracing::info;
use tracing_subscriber::EnvFilter;

fn main() -> Result<()> {
    init_tracing();
    info!(
        version = env!("CARGO_PKG_VERSION"),
        "radiobox-audio-tee starting"
    );
    run()
}

#[cfg(target_os = "linux")]
fn run() -> Result<()> {
    // Phase 2 task 3.6: standalone reader thread (no workers yet — fan-out
    // queues land in task 3.11). The reader opens hw:Loopback,1,0, reads
    // 1024-frame periods, downmixes to mono, and emits a heartbeat trace.
    reader::run()
}

#[cfg(not(target_os = "linux"))]
fn run() -> Result<()> {
    info!("radiobox-audio-tee is Linux-only; this non-Linux build is a stub");
    Ok(())
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,radiobox_audio_tee=debug"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .init();
}
