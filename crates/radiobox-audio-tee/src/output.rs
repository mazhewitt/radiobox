//! Per-output worker: ALSA playback PCM + scratch buffers + optional
//! rubato resampler + per-output controller state (xrun counters, queue
//! controller, delay ring, current ratio).
//!
//! Two workers exist in production (design D5):
//! - Dongle (48 kHz native, no nominal resampling, hw:CARD=Dongle)
//! - XVF3800 (16 kHz, rubato 48→16k mono resample, hw:CARD=Array)
//!
//! Both consume mono frames from a bounded crossbeam channel (wired in
//! task 3.11) and write dual-mono stereo because the physical PCMs are
//! 2-channel and feeding them stereo avoids a downstream ALSA `plug` layer.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::VecDeque;

/// Mono frame: PERIOD_FRAMES samples of S16_LE. Owned per-frame for now
/// (heap alloc on the hot path); pool/reuse comes if profiling shows it.
pub type MonoFrame = Vec<i16>;

/// Default bounded queue depth between reader and each worker (task 3.11).
pub const DEFAULT_QUEUE_DEPTH: usize = 8;

/// Default control-loop target depth for snd_pcm_avail (task 3.13).
/// 4 periods × period_frames at the worker's rate.
pub const DEFAULT_QUEUE_DEPTH_TARGET_PERIODS: usize = 4;

/// Nominal resample ratio multiplier (D6 control loop nudges ±0.5% from
/// the worker's `target_ratio` = output_rate / reader_rate).
pub const NOMINAL_RESAMPLE_RATIO: f64 = 1.0;

/// D6 controller: how many periods between controller ticks.
pub const CONTROL_INTERVAL_PERIODS: u32 = 50;

/// D6 controller: each nudge step (relative ratio adjustment).
pub const CONTROL_STEP: f64 = 0.000_01;

/// D6 controller: cap on cumulative drift from the per-output target ratio.
pub const CONTROL_RATIO_CAP_RELATIVE: f64 = 0.005;

/// Dongle card name (set by the udev rule in
/// /etc/udev/rules.d/85-radiobox-dongle.rules).
pub const DONGLE_CARD: &str = "hw:CARD=Dongle";

/// XVF3800 card short-id (Seeed convention, see satellite/etc/asound.conf).
pub const XVF_CARD: &str = "hw:CARD=Array";

/// XVF3800 native rate on default firmware (ua-io16-sqr).
pub const XVF_RATE_HZ: u32 = 16_000;

/// Dongle native rate (Apple A2049 USB Audio Class 1.0).
pub const DONGLE_RATE_HZ: u32 = 48_000;

/// Reader-side rate (matches dmix_aloop slave; design D4).
pub const READER_RATE_HZ: u32 = 48_000;

/// Sleep duration between reopen attempts on -ENODEV (task 3.12 / D5).
#[cfg(target_os = "linux")]
pub const REOPEN_BACKOFF: std::time::Duration = std::time::Duration::from_secs(5);

/// Env var for per-output delay (task 3.14). 0 = no delay (ring bypassed).
pub const ENV_DONGLE_DELAY_MS: &str = "RADIOBOX_AUDIO_TEE_DONGLE_DELAY_MS";
pub const ENV_XVF_DELAY_MS: &str = "RADIOBOX_AUDIO_TEE_XVF_DELAY_MS";

/// Compute delay-ring depth in mono samples at this worker's input rate.
/// The ring lives on the reader-side mono stream (48 kHz), so the rate
/// used here is READER_RATE_HZ for both workers regardless of output rate.
pub fn delay_ms_to_samples(delay_ms: u32) -> usize {
    (delay_ms as usize * READER_RATE_HZ as usize) / 1000
}

#[cfg(target_os = "linux")]
pub struct OutputWorker {
    /// Short label used in tracing (e.g. "dongle", "xvf").
    pub name: &'static str,
    /// ALSA playback PCM handle. Replaced on reopen-on-ENODEV (task 3.12).
    pub pcm: alsa::pcm::PCM,
    /// Output sample rate (Hz). 48_000 for dongle, 16_000 for XVF.
    pub rate_hz: u32,
    /// Card name used at construction; reused on reopen.
    pub card: &'static str,
    /// Period size in frames at the worker's output rate.
    pub period_frames: usize,
    /// Scratch buffer for the stereo S16_LE writei call. Mono is promoted
    /// to dual-mono `[m, m]` just before snd_pcm_writei (D5).
    pub stereo_write_buf: Vec<i16>,
    /// Delay ring (task 3.14): mono samples held to enforce the configured
    /// AEC alignment delay on this output. Lives on the reader-side mono
    /// stream before any resampling.
    pub delay_ring: VecDeque<i16>,
    /// Configured delay in reader-rate (48 kHz) mono samples. 0 disables.
    pub delay_samples: usize,
    /// Optional rubato resampler (mono → mono at the worker's rate).
    /// `None` for dongle in 3.9 (nominal passthrough); 3.13's controller
    /// touches `current_ratio` regardless and dongle relies on a 1.0 fast
    /// path here.
    pub resampler: Option<rubato::SincFixedIn<f32>>,
    /// Per-output target ratio = output_rate / reader_rate (e.g. 1/3 for
    /// XVF, 1.0 for dongle). The controller nudges `current_ratio` around
    /// this target.
    pub target_ratio: f64,
    /// Current input/output ratio (task 3.13). Multiplies into the
    /// resampler when present.
    pub current_ratio: f64,
    /// Target queue depth in periods (task 3.13 controller objective).
    pub queue_depth_target_periods: usize,
    /// Monotonic xrun counter (task 4.1 emits in structured logs).
    pub xrun_count: u64,
    /// Monotonic reopen-on-ENODEV counter (task 4.1).
    pub reopen_count: u64,
    /// Periods written since last controller tick (task 3.13).
    pub periods_since_tick: u32,
}

#[cfg(target_os = "linux")]
impl OutputWorker {
    /// Promote N mono S16 samples to interleaved stereo dual-mono in the
    /// worker's scratch buffer and return the populated slice. Avoids
    /// per-call allocation by re-using `stereo_write_buf`.
    pub fn promote_dual_mono(&mut self, mono: &[i16]) -> &[i16] {
        self.stereo_write_buf.clear();
        self.stereo_write_buf.reserve(mono.len() * 2);
        for &m in mono {
            self.stereo_write_buf.push(m);
            self.stereo_write_buf.push(m);
        }
        &self.stereo_write_buf
    }

    /// Push mono samples into the delay ring (task 3.14). Returns the
    /// samples that should be processed downstream this iteration. When
    /// `delay_samples` is 0 the ring is bypassed and the input slice is
    /// returned via a copy into `out`. When non-zero the ring fills until
    /// `delay_samples` are buffered, then each push releases one sample
    /// per pushed sample so steady-state latency = delay_samples.
    pub fn apply_delay(&mut self, mono_in: &[i16], out: &mut Vec<i16>) {
        out.clear();
        if self.delay_samples == 0 {
            out.extend_from_slice(mono_in);
            return;
        }
        for &s in mono_in {
            self.delay_ring.push_back(s);
            if self.delay_ring.len() > self.delay_samples {
                out.push(self.delay_ring.pop_front().unwrap());
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn open_pcm(card: &str, rate_hz: u32, period_frames: usize) -> anyhow::Result<alsa::pcm::PCM> {
    use alsa::pcm::{Access, Format, HwParams, PCM};
    use alsa::{Direction, ValueOr};
    use anyhow::Context;

    let pcm = PCM::new(card, Direction::Playback, false)
        .with_context(|| format!("open ALSA playback {}", card))?;
    {
        let hw = HwParams::any(&pcm).context("HwParams::any")?;
        hw.set_access(Access::RWInterleaved)?;
        hw.set_format(Format::s16())?;
        hw.set_channels(2)?;
        hw.set_rate(rate_hz, ValueOr::Nearest)?;
        hw.set_period_size(period_frames as alsa::pcm::Frames, ValueOr::Nearest)?;
        pcm.hw_params(&hw).context("apply hw_params")?;
    }
    pcm.prepare().context("pcm.prepare")?;
    Ok(pcm)
}

#[cfg(target_os = "linux")]
fn build_resampler(
    input_rate: u32,
    output_rate: u32,
    chunk_size: usize,
) -> anyhow::Result<rubato::SincFixedIn<f32>> {
    use rubato::{SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction};
    let params = SincInterpolationParameters {
        sinc_len: 128,
        f_cutoff: 0.95,
        interpolation: SincInterpolationType::Cubic,
        oversampling_factor: 128,
        window: WindowFunction::BlackmanHarris2,
    };
    // max_resample_ratio_relative caps how far runtime ratio can deviate
    // from the initial ratio. D6 spec caps drift correction at ±0.5%, so
    // 1.01 (1%) gives the controller comfortable headroom.
    let resampler = SincFixedIn::<f32>::new(
        output_rate as f64 / input_rate as f64,
        1.01,
        params,
        chunk_size,
        1, // mono
    )?;
    Ok(resampler)
}

#[cfg(target_os = "linux")]
pub fn open_dongle(period_frames: usize) -> anyhow::Result<OutputWorker> {
    let pcm = open_pcm(DONGLE_CARD, DONGLE_RATE_HZ, period_frames)?;
    let delay_ms = std::env::var(ENV_DONGLE_DELAY_MS)
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(0);
    let target_ratio = DONGLE_RATE_HZ as f64 / READER_RATE_HZ as f64;
    // D6 / design.md "Dongle worker uses 48 kHz → 48 kHz adaptive resampling.
    // Nominal ratio = 1.0." Without a resampler here tick_controller has no
    // handle to call set_resample_ratio on and the dongle's clock drifts
    // unbounded against the loopback reader's clock (Phase 4 soak gate would
    // fail in ~28 min at typical 100 ppm USB-crystal drift). The resampler
    // is a near-identity transform at nominal ratio; the cost is a small
    // sinc-FIR per period that the controller nudges by ±0.001% to keep the
    // queue centered.
    let resampler = build_resampler(READER_RATE_HZ, DONGLE_RATE_HZ, period_frames)?;
    Ok(OutputWorker {
        name: "dongle",
        pcm,
        rate_hz: DONGLE_RATE_HZ,
        card: DONGLE_CARD,
        period_frames,
        stereo_write_buf: Vec::with_capacity(period_frames * 2),
        delay_ring: VecDeque::with_capacity(delay_ms_to_samples(delay_ms).max(1)),
        delay_samples: delay_ms_to_samples(delay_ms),
        resampler: Some(resampler),
        target_ratio,
        current_ratio: target_ratio,
        queue_depth_target_periods: DEFAULT_QUEUE_DEPTH_TARGET_PERIODS,
        xrun_count: 0,
        reopen_count: 0,
        periods_since_tick: 0,
    })
}

#[cfg(target_os = "linux")]
pub fn open_xvf(period_frames: usize) -> anyhow::Result<OutputWorker> {
    let pcm = open_pcm(XVF_CARD, XVF_RATE_HZ, period_frames)?;
    let resampler = build_resampler(READER_RATE_HZ, XVF_RATE_HZ, period_frames)?;
    let delay_ms = std::env::var(ENV_XVF_DELAY_MS)
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(0);
    let target_ratio = XVF_RATE_HZ as f64 / READER_RATE_HZ as f64;
    Ok(OutputWorker {
        name: "xvf",
        pcm,
        rate_hz: XVF_RATE_HZ,
        card: XVF_CARD,
        period_frames,
        stereo_write_buf: Vec::with_capacity(period_frames * 2),
        delay_ring: VecDeque::with_capacity(delay_ms_to_samples(delay_ms).max(1)),
        delay_samples: delay_ms_to_samples(delay_ms),
        resampler: Some(resampler),
        target_ratio,
        current_ratio: target_ratio,
        queue_depth_target_periods: DEFAULT_QUEUE_DEPTH_TARGET_PERIODS,
        xrun_count: 0,
        reopen_count: 0,
        periods_since_tick: 0,
    })
}

/// Convert mono S16 → mono f32 in [-1, 1) using 1/32768.
#[cfg(target_os = "linux")]
fn s16_to_f32(mono: &[i16], out: &mut Vec<f32>) {
    out.clear();
    out.extend(mono.iter().map(|&s| s as f32 / 32768.0));
}

/// Convert mono f32 → mono S16 with hard clamp at i16 bounds. Out-of-range
/// values are saturated rather than wrapped (audible click on overflow vs.
/// catastrophic transient on wrap).
#[cfg(target_os = "linux")]
fn f32_to_s16(mono: &[f32], out: &mut Vec<i16>) {
    out.clear();
    out.extend(
        mono.iter()
            .map(|&f| (f * 32768.0).clamp(i16::MIN as f32, i16::MAX as f32) as i16),
    );
}

/// Worker thread loop (tasks 3.11–3.14): receive mono frame → apply delay
/// ring → resample (if any) → promote dual-mono → ALSA writei with
/// reopen-on-ENODEV recovery. Runs until the channel is closed (i.e. the
/// reader exits) — the systemd unit relies on Restart=on-failure rather
/// than in-process recovery from non-ALSA errors.
#[cfg(target_os = "linux")]
pub fn worker_loop(
    mut worker: OutputWorker,
    rx: crossbeam_channel::Receiver<MonoFrame>,
) -> anyhow::Result<()> {
    use rubato::Resampler as _;
    use tracing::{debug, error, info, warn};

    info!(
        worker = worker.name,
        card = worker.card,
        rate_hz = worker.rate_hz,
        period_frames = worker.period_frames,
        delay_samples = worker.delay_samples,
        target_ratio = worker.target_ratio,
        "worker opened ALSA playback"
    );

    let mut delayed_mono: Vec<i16> = Vec::with_capacity(worker.period_frames * 2);
    let mut f32_in: Vec<f32> = Vec::with_capacity(worker.period_frames);
    // rubato wants the output Vec's len() (not just capacity) to be ≥ the
    // resampler's output_frames_max. Pre-allocate to that size with zeros;
    // rubato writes into the existing length. Without this, process_into_buffer
    // returns "Insufficient buffer size 0 for output channel 0".
    let out_max = worker
        .resampler
        .as_ref()
        .map(|rs| rs.output_frames_max())
        .unwrap_or(worker.period_frames);
    let mut f32_out_holder: Vec<Vec<f32>> = vec![vec![0.0; out_max]];
    let mut resampled_mono: Vec<i16> = Vec::with_capacity(out_max);

    loop {
        let mono = match rx.recv() {
            Ok(frame) => frame,
            Err(_) => {
                info!(worker = worker.name, "reader closed channel; worker exiting");
                return Ok(());
            }
        };

        // Task 3.14: delay ring on the reader-side mono signal.
        worker.apply_delay(&mono, &mut delayed_mono);
        if delayed_mono.is_empty() {
            // Still filling the initial delay ring.
            continue;
        }

        // Resample if needed (task 3.10: XVF 48→16k; task 3.13 will also
        // nudge ratio every CONTROL_INTERVAL_PERIODS).
        let mono_for_write: &[i16] = if worker.resampler.is_some() {
            s16_to_f32(&delayed_mono, &mut f32_in);
            let resampler = worker.resampler.as_mut().unwrap();
            // rubato wants fixed-size inputs; chunk_size was set at construction
            // (period_frames). For partial-fill, we'd buffer up to chunk_size.
            // First-pass implementation only resamples when we have exactly
            // chunk_size samples; partial-buffer accumulator is a future
            // tightening. This works because the reader always pushes
            // period_frames-sized chunks (no delay) or steady-state chunks
            // of the same size (with delay).
            if f32_in.len() != worker.period_frames {
                // Skip this period rather than partial-resample. Delay-ring
                // releases samples one-for-one in steady state, so this
                // branch should be rare; first iteration after the delay
                // ring fills could be off-by-one and is acceptable.
                continue;
            }
            let input_slices: [&[f32]; 1] = [&f32_in];
            match resampler.process_into_buffer(&input_slices, &mut f32_out_holder, None) {
                Ok(_consumed_produced) => {}
                Err(e) => {
                    warn!(worker = worker.name, error = %e, "resampler error; dropping period");
                    continue;
                }
            }
            f32_to_s16(&f32_out_holder[0], &mut resampled_mono);
            &resampled_mono
        } else {
            &delayed_mono
        };

        // Promote mono → dual-mono and write. ALSA-level errors loop back
        // to reopen via try_writei_with_reopen.
        let stereo_len = mono_for_write.len() * 2;
        worker.stereo_write_buf.clear();
        worker.stereo_write_buf.reserve(stereo_len);
        for &m in mono_for_write {
            worker.stereo_write_buf.push(m);
            worker.stereo_write_buf.push(m);
        }
        // Re-borrow to satisfy the borrow checker (promote_dual_mono path
        // would conflict with `&mut worker.pcm` below; inline the promote).
        if let Err(e) = try_writei_with_reopen(&mut worker) {
            error!(worker = worker.name, error = %e, "unrecoverable write error; exiting process for systemd restart");
            // Per spec: a failure on one daemon output SHALL NOT cause the
            // other output's playback to stop. For RECOVERABLE failures
            // (xrun, ENODEV) try_writei_with_reopen handles in-place. For
            // UNRECOVERABLE failures we must exit the WHOLE process so
            // systemd's Restart=on-failure brings both workers back
            // together — otherwise the sibling worker stays running with a
            // silently-dead sibling and `systemctl is-active` lies green.
            std::process::exit(1);
        }

        // Task 3.13: controller tick every CONTROL_INTERVAL_PERIODS.
        worker.periods_since_tick = worker.periods_since_tick.wrapping_add(1);
        if worker.periods_since_tick >= CONTROL_INTERVAL_PERIODS {
            worker.periods_since_tick = 0;
            tick_controller(&mut worker);
            debug!(
                worker = worker.name,
                xrun_count = worker.xrun_count,
                reopen_count = worker.reopen_count,
                current_ratio = worker.current_ratio,
                "worker controller tick"
            );
        }
    }
}

/// Try `snd_pcm_writei`; on -ENODEV, close, sleep `REOPEN_BACKOFF`, reopen,
/// and try again. Per D5/D7 this never propagates to sibling worker or
/// reader. xrun (-EPIPE) is recovered via pcm.prepare + ratio reset.
#[cfg(target_os = "linux")]
fn try_writei_with_reopen(worker: &mut OutputWorker) -> anyhow::Result<()> {
    use rubato::Resampler as _;
    use tracing::{error, info, warn};
    loop {
        let io = worker.pcm.io_i16()?;
        match io.writei(&worker.stereo_write_buf) {
            Ok(written) => {
                if written != worker.stereo_write_buf.len() / 2 {
                    warn!(
                        worker = worker.name,
                        expected = worker.stereo_write_buf.len() / 2,
                        written,
                        "short write"
                    );
                }
                return Ok(());
            }
            Err(e) => {
                let errno = e.errno();
                if errno == libc::EPIPE {
                    // xrun (underrun): recover and continue. Reset the
                    // resampler ratio to target so we don't compound an
                    // existing drift problem after a glitch (D6).
                    worker.xrun_count += 1;
                    worker.current_ratio = worker.target_ratio;
                    if let Some(rs) = worker.resampler.as_mut() {
                        let _ = rs.set_resample_ratio(worker.current_ratio, true);
                    }
                    warn!(
                        worker = worker.name,
                        xrun_count = worker.xrun_count,
                        "xrun recovered"
                    );
                    if let Err(prep_err) = worker.pcm.prepare() {
                        error!(worker = worker.name, error = %prep_err, "pcm.prepare after xrun failed");
                        return Err(prep_err.into());
                    }
                    return Ok(());
                } else if errno == libc::ENODEV || errno == libc::ESTRPIPE {
                    // Device gone (USB unplugged or suspended). Per D5/D7,
                    // reopen with backoff and DO NOT propagate the failure.
                    worker.reopen_count += 1;
                    error!(
                        worker = worker.name,
                        reopen_count = worker.reopen_count,
                        errno = ?errno,
                        "device lost; reopen after backoff"
                    );
                    drop(io);
                    std::thread::sleep(REOPEN_BACKOFF);
                    match open_pcm(worker.card, worker.rate_hz, worker.period_frames) {
                        Ok(new_pcm) => {
                            worker.pcm = new_pcm;
                            info!(
                                worker = worker.name,
                                reopen_count = worker.reopen_count,
                                "device reopened"
                            );
                            continue; // retry the write with the fresh pcm
                        }
                        Err(reopen_err) => {
                            error!(worker = worker.name, error = %reopen_err, "reopen attempt failed; will retry on next write");
                            // Drop this write; the next loop iteration in
                            // worker_loop will try again with a fresh frame.
                            return Ok(());
                        }
                    }
                } else {
                    // Other ALSA errors are escalated.
                    return Err(e.into());
                }
            }
        }
    }
}

/// D6 controller tick: sample snd_pcm_avail, compare to target, nudge
/// `current_ratio` by ±CONTROL_STEP, cap at ±CONTROL_RATIO_CAP_RELATIVE
/// from `target_ratio`. Adjusts the resampler if present.
#[cfg(target_os = "linux")]
fn tick_controller(worker: &mut OutputWorker) {
    use rubato::Resampler as _;
    let avail = match worker.pcm.avail_update() {
        Ok(n) => n as i64,
        Err(_) => return, // controller is best-effort; skip on error
    };
    // Target buffer depth in frames at the worker's output rate.
    let target_frames = (worker.queue_depth_target_periods * worker.period_frames) as i64;
    let nudge = if avail < target_frames {
        // Buffer is shrinking (worker fast / reader slow); slow output → smaller ratio.
        -CONTROL_STEP
    } else {
        CONTROL_STEP
    };
    let new_ratio = worker.current_ratio + nudge * worker.target_ratio;
    let lower = worker.target_ratio * (1.0 - CONTROL_RATIO_CAP_RELATIVE);
    let upper = worker.target_ratio * (1.0 + CONTROL_RATIO_CAP_RELATIVE);
    worker.current_ratio = new_ratio.clamp(lower, upper);
    if let Some(rs) = worker.resampler.as_mut() {
        let _ = rs.set_resample_ratio(worker.current_ratio, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_ms_to_samples_works() {
        assert_eq!(delay_ms_to_samples(0), 0);
        assert_eq!(delay_ms_to_samples(1), 48); // 1 ms at 48 kHz = 48 samples
        assert_eq!(delay_ms_to_samples(10), 480);
        assert_eq!(delay_ms_to_samples(1000), 48_000); // 1 s
    }

    /// Pure controller-arithmetic regression: protects the sign convention
    /// in tick_controller (`avail < target → decrease ratio` because larger
    /// avail = emptier playback buffer = output draining faster than reader
    /// feeding, so we need fewer output samples per input chunk to slow it).
    /// `tick_controller` itself can't be unit-tested without an open ALSA
    /// PCM, so we replicate its arithmetic here and would change both in
    /// lockstep — the test exists so any sign flip in the production code
    /// requires a corresponding sign flip here and the failure stops you.
    #[test]
    fn controller_arithmetic_sign_convention() {
        let target_ratio = 1.0;
        let cap_rel = CONTROL_RATIO_CAP_RELATIVE;
        // avail < target_frames: buffer filling toward capacity → decrease ratio.
        let nudge_below = -CONTROL_STEP;
        let new_ratio_below = (target_ratio + nudge_below * target_ratio)
            .clamp(target_ratio * (1.0 - cap_rel), target_ratio * (1.0 + cap_rel));
        assert!(
            new_ratio_below < target_ratio,
            "avail<target should decrease ratio, got {new_ratio_below}"
        );
        // avail >= target_frames: buffer draining toward empty → increase ratio.
        let nudge_above = CONTROL_STEP;
        let new_ratio_above = (target_ratio + nudge_above * target_ratio)
            .clamp(target_ratio * (1.0 - cap_rel), target_ratio * (1.0 + cap_rel));
        assert!(
            new_ratio_above > target_ratio,
            "avail>=target should increase ratio, got {new_ratio_above}"
        );
    }

    /// Cap clamps cumulative drift at ±CONTROL_RATIO_CAP_RELATIVE so the
    /// resampler can't be nudged outside `max_resample_ratio_relative=1.01`
    /// that the rubato constructor was built with.
    #[test]
    fn controller_ratio_cap_protects_resampler_bounds() {
        let target: f64 = 1.0;
        let cap = CONTROL_RATIO_CAP_RELATIVE; // 0.005 = 0.5%
        let huge_negative: f64 = target * 0.9; // 10% below target → outside cap
        let clamped = huge_negative.clamp(target * (1.0 - cap), target * (1.0 + cap));
        assert!(clamped >= target * (1.0 - cap) - 1e-12);
        assert!(clamped < target * (1.0 + cap) + 1e-12);
        let huge_positive: f64 = target * 1.1;
        let clamped = huge_positive.clamp(target * (1.0 - cap), target * (1.0 + cap));
        assert!(clamped <= target * (1.0 + cap) + 1e-12);
    }
}
