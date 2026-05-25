//! Reader thread: opens `hw:Loopback,1,0` for capture, blocking reads of
//! 1024 stereo frames at 48 kHz S16_LE, downmixes to mono per design D13,
//! and (in Phase 2 tasks 3.11+) pushes mono frames onto bounded queues
//! consumed by the per-output worker threads.
//!
//! For now (task 3.6) this is a standalone loop that reads + downmixes
//! + emits a heartbeat trace event every `TRACE_INTERVAL_PERIODS`. The
//! queue plumbing lands in task 3.11.

use anyhow::{Context, Result};
use std::time::Instant;
use tracing::{debug, info, warn};

use crate::downmix::downmix_stereo_to_mono;

pub const SAMPLE_RATE_HZ: u32 = 48_000;
pub const CHANNELS: u8 = 2;
pub const PERIOD_FRAMES: usize = 1024;
pub const LOOPBACK_CAPTURE_DEVICE: &str = "hw:Loopback,1,0";

/// Emit a heartbeat trace event every N periods (~21 ms each at 48 kHz/1024
/// frames, so 100 periods ≈ 2.1 s). Tuned to be quiet under healthy
/// operation but frequent enough that absence reads as "reader stalled".
pub const TRACE_INTERVAL_PERIODS: u32 = 100;

#[cfg(target_os = "linux")]
pub fn run() -> Result<()> {
    use alsa::pcm::{Access, Format, HwParams, PCM};
    use alsa::{Direction, ValueOr};

    let pcm = PCM::new(LOOPBACK_CAPTURE_DEVICE, Direction::Capture, false)
        .with_context(|| format!("open ALSA capture {}", LOOPBACK_CAPTURE_DEVICE))?;
    {
        let hw = HwParams::any(&pcm).context("HwParams::any")?;
        hw.set_access(Access::RWInterleaved)?;
        hw.set_format(Format::s16())?;
        hw.set_channels(CHANNELS as u32)?;
        hw.set_rate(SAMPLE_RATE_HZ, ValueOr::Nearest)?;
        hw.set_period_size(PERIOD_FRAMES as alsa::pcm::Frames, ValueOr::Nearest)?;
        pcm.hw_params(&hw).context("apply hw_params")?;
    }
    pcm.prepare().context("pcm.prepare")?;
    pcm.start().context("pcm.start")?;

    info!(
        device = LOOPBACK_CAPTURE_DEVICE,
        rate = SAMPLE_RATE_HZ,
        channels = CHANNELS,
        period_frames = PERIOD_FRAMES,
        "reader opened ALSA capture"
    );

    let io = pcm.io_i16().context("io_i16")?;
    let mut stereo_buf = vec![0i16; PERIOD_FRAMES * CHANNELS as usize];
    let mut mono_buf = vec![0i16; PERIOD_FRAMES];
    let mut period_count: u32 = 0;
    let mut last_trace = Instant::now();

    loop {
        let frames = io.readi(&mut stereo_buf).context("alsa readi")?;
        if frames != PERIOD_FRAMES {
            warn!(expected = PERIOD_FRAMES, got = frames, "short read");
        }
        downmix_stereo_to_mono(&stereo_buf[..frames * 2], &mut mono_buf[..frames]);
        // TODO (task 3.11): push mono_buf[..frames] to bounded queues
        // for both output workers via crossbeam-channel try_send (drop-oldest
        // failsafe on rejection).
        period_count += 1;
        if period_count % TRACE_INTERVAL_PERIODS == 0 {
            let elapsed = last_trace.elapsed();
            let period_us = elapsed.as_micros() / TRACE_INTERVAL_PERIODS as u128;
            debug!(
                period_count,
                period_us = period_us as u64,
                "reader heartbeat"
            );
            last_trace = Instant::now();
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn run() -> Result<()> {
    anyhow::bail!("reader::run requires Linux ALSA; this build is a non-Linux stub")
}
