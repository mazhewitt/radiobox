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
    use crate::output::{open_dongle, open_xvf, worker_loop, DEFAULT_QUEUE_DEPTH};
    use crate::reader::{run_with_fanout, FanoutChannel, PERIOD_FRAMES};

    // Open both outputs first so an early failure (e.g. dongle unplugged)
    // surfaces before we spend cycles on the reader / workers spawn dance.
    let dongle = open_dongle(PERIOD_FRAMES)?;
    let xvf = open_xvf(PERIOD_FRAMES)?;

    let (dongle_tx, dongle_rx) = crossbeam_channel::bounded(DEFAULT_QUEUE_DEPTH);
    let (xvf_tx, xvf_rx) = crossbeam_channel::bounded(DEFAULT_QUEUE_DEPTH);
    let dongle_drain = dongle_rx.clone();
    let xvf_drain = xvf_rx.clone();

    // Workers run in their own threads; the daemon process exits if either
    // returns Err. Per design D5/D7 the workers self-recover from ALSA
    // errors (xrun, ENODEV), so reaching a propagated Err is rare and
    // systemd's Restart=on-failure (set in the Quadlet template) covers it.
    let dongle_handle = std::thread::Builder::new()
        .name("audio-tee-dongle".into())
        .spawn(move || worker_loop(dongle, dongle_rx))?;
    let xvf_handle = std::thread::Builder::new()
        .name("audio-tee-xvf".into())
        .spawn(move || worker_loop(xvf, xvf_rx))?;

    let channels = vec![
        FanoutChannel {
            tx: dongle_tx,
            drain_rx: dongle_drain,
            name: "dongle",
            drop_count: 0,
        },
        FanoutChannel {
            tx: xvf_tx,
            drain_rx: xvf_drain,
            name: "xvf",
            drop_count: 0,
        },
    ];

    // Reader runs on the main thread and blocks until it errors (ALSA
    // read failure on the loopback PCM). On exit, the worker channels
    // get dropped, which signals the worker threads to exit too — we
    // join them before propagating the reader's error so logs flush.
    let reader_result = run_with_fanout(channels);
    let dongle_join = dongle_handle.join();
    let xvf_join = xvf_handle.join();
    if let Err(e) = &reader_result {
        tracing::error!(error = %e, "reader exited with error");
    }
    if let Err(e) = dongle_join {
        tracing::error!(panic = ?e, "dongle worker panicked");
    }
    if let Err(e) = xvf_join {
        tracing::error!(panic = ?e, "xvf worker panicked");
    }
    reader_result
}

#[cfg(not(target_os = "linux"))]
fn run() -> Result<()> {
    info!("radiobox-audio-tee is Linux-only; this non-Linux build is a stub");
    Ok(())
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,radiobox_audio_tee=debug"));

    // Task 3.15: prefer the journald sink on Linux so structured fields
    // land in journalctl --output=json with their key/value shape intact
    // (lets task 4.x consumers query xrun_count, queue_depth, etc. as
    // first-class fields). Fall back to stderr fmt if journald isn't
    // reachable (e.g. running locally outside systemd) so the daemon
    // still produces visible logs.
    #[cfg(target_os = "linux")]
    {
        match tracing_journald::layer() {
            Ok(journald) => {
                use tracing_subscriber::layer::SubscriberExt as _;
                use tracing_subscriber::util::SubscriberInitExt as _;
                tracing_subscriber::registry()
                    .with(filter)
                    .with(journald)
                    .init();
                return;
            }
            Err(e) => {
                eprintln!(
                    "tracing-journald layer failed ({e}); falling back to stderr fmt"
                );
            }
        }
    }

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .init();
}
