//! Reader thread: opens `hw:Loopback,1,0` for capture, blocking reads of
//! 1024 stereo frames at 48 kHz S16_LE, downmixes to mono per design D13,
//! and fans the mono frames out to both worker queues via try_send with
//! drop-oldest backpressure (task 3.11).
//!
//! Drop-oldest rationale: if a worker stalls, we want the reader to keep
//! draining the loopback (otherwise dmix writers back-pressure the whole
//! satellite audio stack). The newest samples are the most relevant for
//! AEC alignment, so we drop the front of the queue and push the new.
//! The xvf_delay_ms env var compensates for the bounded queue depth.

use std::sync::Arc;

use anyhow::Result;

use crate::output::{MonoFrame, WorkerMetrics};

pub const SAMPLE_RATE_HZ: u32 = 48_000;
pub const CHANNELS: u8 = 2;
pub const PERIOD_FRAMES: usize = 1024;
pub const LOOPBACK_CAPTURE_DEVICE: &str = "hw:Loopback,1,0";

/// Emit a heartbeat trace event every N periods (~21 ms each at 48 kHz/1024
/// frames, so 100 periods ≈ 2.1 s). Tuned to be quiet under healthy
/// operation but frequent enough that absence reads as "reader stalled".
pub const TRACE_INTERVAL_PERIODS: u32 = 100;

/// One per-output channel: a Sender for normal push and a Receiver for
/// drop-oldest drain. The Receiver here is a clone — workers hold their
/// own clone and consume from the same MPMC queue. Reader's drain
/// try_recv competes harmlessly with worker's recv.
pub struct FanoutChannel {
    pub tx: crossbeam_channel::Sender<MonoFrame>,
    pub drain_rx: crossbeam_channel::Receiver<MonoFrame>,
    pub name: &'static str,
    pub drop_count: u64,
    /// Shared metrics surface from the corresponding worker. The reader
    /// reads (load) these at heartbeat to emit the combined per-control-window
    /// log record (task 4.1). Workers write (store) with relaxed atomics
    /// from their own thread.
    pub metrics: Arc<WorkerMetrics>,
}

#[cfg(target_os = "linux")]
pub fn run_with_fanout(mut channels: Vec<FanoutChannel>) -> Result<()> {
    use crate::downmix::downmix_stereo_to_mono;
    use alsa::pcm::{Access, Format, HwParams, PCM};
    use alsa::{Direction, ValueOr};
    use anyhow::Context;
    use std::time::Instant;
    use tracing::{info, warn};

    // Find each worker's metrics by name so we can publish the combined
    // per-control-window record. Hardcoding the two production names keeps
    // the field-name shape stable for downstream jq queries (task 4.1).
    let dongle_metrics: Option<Arc<WorkerMetrics>> = channels
        .iter()
        .find(|c| c.name == "dongle")
        .map(|c| Arc::clone(&c.metrics));
    let xvf_metrics: Option<Arc<WorkerMetrics>> = channels
        .iter()
        .find(|c| c.name == "xvf")
        .map(|c| Arc::clone(&c.metrics));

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
        fanout = channels.len(),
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

        // Fan out mono → both workers with drop-oldest backpressure.
        let mono_owned: MonoFrame = mono_buf[..frames].to_vec();
        for ch in channels.iter_mut() {
            try_send_drop_oldest(ch, mono_owned.clone());
        }

        period_count += 1;
        if period_count % TRACE_INTERVAL_PERIODS == 0 {
            let elapsed = last_trace.elapsed();
            let period_us_reader = (elapsed.as_micros() / TRACE_INTERVAL_PERIODS as u128) as u64;
            let drops_dongle = channels
                .iter()
                .find(|c| c.name == "dongle")
                .map(|c| c.drop_count)
                .unwrap_or(0);
            let drops_xvf = channels
                .iter()
                .find(|c| c.name == "xvf")
                .map(|c| c.drop_count)
                .unwrap_or(0);
            let (xrun_d, reopen_d, qd_d, ratio_d, pu_d) = snapshot_metrics(&dongle_metrics);
            let (xrun_x, reopen_x, qd_x, ratio_x, pu_x) = snapshot_metrics(&xvf_metrics);
            // info!-level so it survives any future EnvFilter tightening
            // and is reliably present in journalctl --output=json.
            info!(
                event = "control_window",
                period_count,
                period_us_reader,
                xrun_count_dongle = xrun_d,
                xrun_count_xvf = xrun_x,
                reopen_events_dongle = reopen_d,
                reopen_events_xvf = reopen_x,
                queue_depth_dongle = qd_d,
                queue_depth_xvf = qd_x,
                resampler_ratio_dongle = ratio_d,
                resampler_ratio_xvf = ratio_x,
                period_us_dongle = pu_d,
                period_us_xvf = pu_x,
                drops_dongle,
                drops_xvf,
                "control window"
            );
            last_trace = Instant::now();
        }
    }
}

/// Snapshot a worker's metrics into the tuple used by the combined record.
/// Returns zeros if metrics is None (which shouldn't happen in production
/// but lets the field-name shape stay stable in case of a misconfigured
/// fanout).
#[cfg(target_os = "linux")]
fn snapshot_metrics(m: &Option<Arc<WorkerMetrics>>) -> (u64, u64, i64, f64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    match m {
        Some(m) => (
            m.xrun_count.load(Relaxed),
            m.reopen_events.load(Relaxed),
            m.queue_depth_frames.load(Relaxed),
            m.ratio(),
            m.period_us.load(Relaxed),
        ),
        None => (0, 0, 0, 0.0, 0),
    }
}

#[cfg(not(target_os = "linux"))]
pub fn run_with_fanout(_channels: Vec<FanoutChannel>) -> Result<()> {
    anyhow::bail!("reader::run_with_fanout requires Linux ALSA; this build is a non-Linux stub")
}

/// Try to push a frame; on full channel, drain one (the oldest) and retry.
/// If the second try also fails (worker raced us and re-filled), increment
/// drop_count and silently discard. The intent is to keep the reader
/// non-blocking; some loss under sustained worker stalls is acceptable.
fn try_send_drop_oldest(ch: &mut FanoutChannel, frame: MonoFrame) {
    use crossbeam_channel::TrySendError;
    match ch.tx.try_send(frame) {
        Ok(()) => {}
        Err(TrySendError::Full(frame)) => {
            // Drop oldest and retry.
            let _ = ch.drain_rx.try_recv();
            if ch.tx.try_send(frame).is_err() {
                ch.drop_count = ch.drop_count.saturating_add(1);
            }
        }
        Err(TrySendError::Disconnected(_)) => {
            ch.drop_count = ch.drop_count.saturating_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::{bounded, Receiver, Sender};

    fn ch(cap: usize) -> (Sender<MonoFrame>, Receiver<MonoFrame>, FanoutChannel) {
        let (tx, rx) = bounded::<MonoFrame>(cap);
        let drain_rx = rx.clone();
        let chan = FanoutChannel {
            tx: tx.clone(),
            drain_rx,
            name: "test",
            drop_count: 0,
            metrics: Arc::new(WorkerMetrics::new("test", 1.0)),
        };
        (tx, rx, chan)
    }

    #[test]
    fn under_capacity_delivers_normally() {
        let (_tx, rx, mut chan) = ch(2);
        try_send_drop_oldest(&mut chan, vec![1, 2, 3]);
        assert_eq!(chan.drop_count, 0);
        assert_eq!(rx.try_recv().ok(), Some(vec![1, 2, 3]));
    }

    #[test]
    fn full_channel_drops_oldest_then_delivers_new() {
        let (_tx, rx, mut chan) = ch(1);
        chan.tx.try_send(vec![1]).unwrap(); // fills the queue
        try_send_drop_oldest(&mut chan, vec![2]);
        // Oldest (1) was drained; newest (2) is now sole occupant.
        assert_eq!(chan.drop_count, 0, "single full-then-drain is not a drop");
        assert_eq!(rx.try_recv().ok(), Some(vec![2]));
    }

    #[test]
    fn full_then_drained_then_filled_again_keeps_newest() {
        // Sequence: fill → drop-oldest → fill → drop-oldest. After two
        // drop-oldest cycles the queue should contain only the most-recent
        // frame, drop_count still 0 (drain succeeded both times).
        let (_tx, rx, mut chan) = ch(1);
        chan.tx.try_send(vec![1]).unwrap();
        try_send_drop_oldest(&mut chan, vec![2]); // drains 1, sends 2
        try_send_drop_oldest(&mut chan, vec![3]); // drains 2, sends 3
        assert_eq!(chan.drop_count, 0);
        assert_eq!(rx.try_recv().ok(), Some(vec![3]));
        // The "second-try Full" branch (where a racing worker re-fills the
        // queue between our drain and our re-send) is hard to construct
        // single-threaded — it's a true race and the failure mode is just
        // an extra drop_count increment. Exercised in production by the
        // worker thread racing the reader; not regression-prone.
    }
}
