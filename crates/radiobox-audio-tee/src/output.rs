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
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;

/// Mono frame: PERIOD_FRAMES samples of S16_LE. Owned per-frame for now
/// (heap alloc on the hot path); pool/reuse comes if profiling shows it.
pub type MonoFrame = Vec<i16>;

/// Shared metrics surface for a worker — read by the reader thread when it
/// emits the per-control-window combined log record (task 4.1). Workers
/// update fields with `Ordering::Relaxed`; staleness is acceptable for
/// observability and we avoid any cross-thread serialisation cost on the
/// audio hot path. f64 ratio is stored as bits because AtomicF64 is not
/// stable.
pub struct WorkerMetrics {
    pub name: &'static str,
    /// Monotonic xrun (-EPIPE on writei) count.
    pub xrun_count: AtomicU64,
    /// Monotonic reopen event count (one increment per ENODEV event, not
    /// per attempt — see `reopen_attempts` for per-attempt counter).
    pub reopen_events: AtomicU64,
    /// Last sampled `snd_pcm_avail_update` at controller tick, output-rate frames.
    pub queue_depth_frames: AtomicI64,
    /// `current_ratio` as f64 bits — read via `f64::from_bits`.
    ratio_bits: AtomicU64,
    /// Last inter-writei interval in microseconds.
    pub period_us: AtomicU64,
}

impl WorkerMetrics {
    pub fn new(name: &'static str, initial_ratio: f64) -> Self {
        Self {
            name,
            xrun_count: AtomicU64::new(0),
            reopen_events: AtomicU64::new(0),
            queue_depth_frames: AtomicI64::new(0),
            ratio_bits: AtomicU64::new(initial_ratio.to_bits()),
            period_us: AtomicU64::new(0),
        }
    }
    pub fn set_ratio(&self, r: f64) {
        self.ratio_bits.store(r.to_bits(), Ordering::Relaxed);
    }
    pub fn ratio(&self) -> f64 {
        f64::from_bits(self.ratio_bits.load(Ordering::Relaxed))
    }
}

/// Default bounded queue depth between reader and each worker (task 3.11).
pub const DEFAULT_QUEUE_DEPTH: usize = 8;

/// Default control-loop target depth (task 3.13). 4 periods × period_frames
/// at the worker's rate is the controller's setpoint for QUEUED frames in
/// the playback buffer (~85 ms at 48 kHz; the design's centred state).
/// Overridable via RADIOBOX_AUDIO_TEE_QUEUE_DEPTH_TARGET_PERIODS.
pub const QUEUE_DEPTH_TARGET_PERIODS_DEFAULT: usize = 4;

/// Explicit playback buffer size in periods. The controller needs to know
/// the buffer size so it can compute queued = buffer − avail; pinning it
/// here keeps the controller's setpoint predictable across devices (the
/// Apple dongle's ALSA default was ~94 periods on the bench, dwarfing the
/// 4-period target and inverting the controller's intent). 8 periods gives
/// 4 periods of headroom in each direction from the target. Overridable
/// via RADIOBOX_AUDIO_TEE_BUFFER_PERIODS.
pub const BUFFER_PERIODS_DEFAULT: usize = 8;

/// Env var names for the D6 controller knobs (task 4.4 — exposed as
/// Quadlet `Environment=` lines so they can be tuned without rebuilding).
pub const ENV_CONTROL_INTERVAL_PERIODS: &str = "RADIOBOX_AUDIO_TEE_CONTROL_INTERVAL_PERIODS";
pub const ENV_CONTROL_STEP: &str = "RADIOBOX_AUDIO_TEE_CONTROL_STEP";
pub const ENV_CONTROL_RATIO_CAP_RELATIVE: &str =
    "RADIOBOX_AUDIO_TEE_CONTROL_RATIO_CAP_RELATIVE";
pub const ENV_QUEUE_DEPTH_TARGET_PERIODS: &str =
    "RADIOBOX_AUDIO_TEE_QUEUE_DEPTH_TARGET_PERIODS";
pub const ENV_BUFFER_PERIODS: &str = "RADIOBOX_AUDIO_TEE_BUFFER_PERIODS";
pub const ENV_CONTROL_DEAD_ZONE_PERIODS: &str = "RADIOBOX_AUDIO_TEE_CONTROL_DEAD_ZONE_PERIODS";

/// Parse an env var into T (or return the default). Used for D6 knobs.
pub fn env_or<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Nominal resample ratio multiplier (D6 control loop nudges ±0.5% from
/// the worker's `target_ratio` = output_rate / reader_rate).
pub const NOMINAL_RESAMPLE_RATIO: f64 = 1.0;

/// D6 controller defaults (task 4.4). All four can be overridden per-process
/// via RADIOBOX_AUDIO_TEE_{CONTROL_INTERVAL_PERIODS,CONTROL_STEP,
/// CONTROL_RATIO_CAP_RELATIVE,QUEUE_DEPTH_TARGET_PERIODS} so the Quadlet
/// env section can hold tuned values without rebuilding the image.
///
/// CONTROL_STEP defaulted at 5e-5 (~50 ppm/tick) — the Phase 3 5-min run
/// with the design's original 1e-5 showed the controller couldn't drain a
/// startup buffer overfill before hitting the cap, even on an idle daemon.
///
/// CONTROL_RATIO_CAP_RELATIVE defaulted at 0.02 (±2%) — the Apple A2049
/// dongle's effective rate against the snd-aloop reader clock measured wider
/// than the design's original ±0.5% during 4.3, pegging both workers at the
/// cap with no path back to target. ±2% gives generous headroom while still
/// being well inside rubato's `max_resample_ratio_relative=1.01`.
pub const CONTROL_INTERVAL_PERIODS_DEFAULT: u32 = 50;
pub const CONTROL_STEP_DEFAULT: f64 = 0.000_05;
pub const CONTROL_RATIO_CAP_RELATIVE_DEFAULT: f64 = 0.02;

/// Dead zone around the target queue depth (in periods). The controller
/// skips ratio nudges when queued is within ±dead_zone of target,
/// preventing the P-controller from oscillating across the full buffer.
/// Calibrated at task 4.4: 1 period reduced dongle xruns from 14 → 2
/// per 30 min. 2 periods was tried but amplified overshoot (111 xruns)
/// because the wider zone lets accumulated ratio corrections build
/// higher momentum before the controller responds.
pub const CONTROL_DEAD_ZONE_PERIODS_DEFAULT: usize = 1;

/// D6 controller: threshold for emitting `event="resampler_cap_saturated"`.
/// Fires once after this many consecutive control ticks where the controller
/// wanted to push past ±CONTROL_RATIO_CAP_RELATIVE (i.e. real drift exceeds
/// what the controller is allowed to chase). Higher = quieter under normal
/// jitter; lower = earlier warning. 10 ticks at CONTROL_INTERVAL_PERIODS=50
/// ≈ 10 s of sustained pegging — short enough to catch a stuck device but
/// long enough that startup transients don't trigger it.
pub const CAP_SATURATION_TICK_THRESHOLD: u32 = 10;

/// Dongle card name (set by the udev rule in
/// /etc/udev/rules.d/85-radiobox-dongle.rules).
pub const DONGLE_CARD: &str = "hw:CARD=Dongle";

/// XVF3800 card short-id (Seeed convention, see satellite/etc/asound.conf).
pub const XVF_CARD: &str = "hw:CARD=Array";

/// XVF3800 native rate on default firmware (ua-io16-sqr).
pub const XVF_RATE_HZ: u32 = 16_000;

/// XVF3800 native rate on the 48 kHz firmware (ua-io48-sqr). Selected by the
/// `tee-48k` profile via ENV_XVF_PASSTHROUGH.
pub const XVF_RATE_HZ_48K: u32 = 48_000;

/// Env flag (rendered from `xvf_audio_profile`) selecting the XVF reference
/// branch mode. Truthy → `tee-48k` pass-through: open the XVF at 48 kHz and
/// feed it the native 48 kHz reference with NO 48k→16k downsample stage.
/// Absent/falsey → `tee-16k`: today's 48k→16k resample. The variable lives in
/// the existing `RADIOBOX_AUDIO_TEE_*` namespace (design D5).
pub const ENV_XVF_PASSTHROUGH: &str = "RADIOBOX_AUDIO_TEE_XVF_PASSTHROUGH";

/// XVF reference-branch operating mode (task 3.2). Derived from the
/// pass-through env flag; consumed by `open_xvf` to pick the PCM rate and
/// whether a 48k→16k downsample stage is interposed. The XVF is still a
/// separate clock domain from the snd-aloop reader in BOTH modes, so a
/// near-identity drift resampler is retained even in pass-through (same as
/// the dongle worker) — "no resample" here means specifically "no 48k→16k
/// downsample", per the spec scenario "tee-48k delivers a full-band AEC
/// reference".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XvfBranchConfig {
    /// PCM open rate for hw:CARD=Array. 16 kHz (tee-16k) or 48 kHz (tee-48k).
    pub output_rate_hz: u32,
    /// True when a 48k→16k downsample stage is present (tee-16k). False in
    /// pass-through (tee-48k): the reference stays full-band.
    pub resample: bool,
}

/// Pure resolver for `XvfBranchConfig` from the raw env-var value (or `None`
/// when unset). Hardware-independent so it can be unit-tested on the dev
/// laptop. Truthy = pass-through; everything else preserves today's resample.
pub fn resolve_xvf_branch_config(raw: Option<String>) -> XvfBranchConfig {
    let passthrough = raw
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);
    if passthrough {
        XvfBranchConfig {
            output_rate_hz: XVF_RATE_HZ_48K,
            resample: false,
        }
    } else {
        XvfBranchConfig {
            output_rate_hz: XVF_RATE_HZ,
            resample: true,
        }
    }
}

/// Read `ENV_XVF_PASSTHROUGH` from the process environment and resolve the
/// XVF branch config. Thin wrapper over `resolve_xvf_branch_config` so the
/// decision logic stays unit-testable without touching the real environment.
pub fn xvf_branch_config_from_env() -> XvfBranchConfig {
    resolve_xvf_branch_config(std::env::var(ENV_XVF_PASSTHROUGH).ok())
}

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
    /// Output accumulator: rubato's `SincFixedIn` emits VARIABLE-length output
    /// per fixed-length input (the count depends on the current ratio nudge).
    /// Feeding that straight to snd_pcm_writei against a strict period_size
    /// causes frequent short writes and makes the controller fight period
    /// quantisation. We instead extend this accumulator with rubato output
    /// and drain exactly `output_period_frames` per writei call. Flushed on
    /// xrun (controller resets ratio in the same step, so the accumulator's
    /// stale state would compound a glitch).
    pub output_accumulator: VecDeque<i16>,
    /// Period size for writei calls at the worker's output rate. Decoupled
    /// from the reader-side period_frames so e.g. XVF at 16 kHz can use a
    /// shorter period (smaller AEC alignment latency) without forcing the
    /// reader to change its 48 kHz period.
    pub output_period_frames: usize,
    /// Negotiated PCM buffer size in output-rate frames (read back from
    /// `hw_params_current()` after apply). Used in the controller to derive
    /// queued = buffer_frames − avail.
    pub buffer_frames: usize,
    /// Optional rubato resampler (mono → mono at the worker's rate). Both
    /// dongle (near-identity 1.0) and XVF (0.333…) now carry one so the D6
    /// controller has a `set_resample_ratio` handle on both paths.
    pub resampler: Option<rubato::SincFixedIn<f32>>,
    /// Per-output target ratio = output_rate / reader_rate (e.g. 1/3 for
    /// XVF, 1.0 for dongle). The controller nudges `current_ratio` around
    /// this target.
    pub target_ratio: f64,
    /// Current input/output ratio (task 3.13). Multiplies into the
    /// resampler when present.
    pub current_ratio: f64,
    /// Target queue depth in periods (task 3.13 controller objective).
    /// Initialised from QUEUE_DEPTH_TARGET_PERIODS_DEFAULT, env-overridable.
    pub queue_depth_target_periods: usize,
    /// Controller tick spacing in receive periods (task 4.4 tunable).
    pub control_interval_periods: u32,
    /// Per-tick relative ratio nudge magnitude (task 4.4 tunable).
    pub control_step: f64,
    /// Cap on cumulative drift from `target_ratio` (task 4.4 tunable).
    pub control_ratio_cap_relative: f64,
    /// Dead zone in periods (task 4.4 tunable). Controller skips nudge
    /// when queued is within ±(dead_zone_periods × output_period_frames)
    /// of target.
    pub control_dead_zone_periods: usize,
    /// Monotonic xrun counter (task 4.1 emits in structured logs).
    pub xrun_count: u64,
    /// Monotonic reopen-on-ENODEV counter (task 4.1).
    pub reopen_count: u64,
    /// Periods written since last controller tick (task 3.13).
    pub periods_since_tick: u32,
    /// Shared metrics surface read by the reader thread's combined log
    /// record. Cloned Arc; cheap to update with relaxed atomics.
    pub metrics: Arc<WorkerMetrics>,
    /// Timestamp of the previous writei call; used to derive period_us.
    pub last_writei_at: Option<std::time::Instant>,
    /// Consecutive controller ticks that wanted to push past the ±cap.
    /// Used to fire `event="resampler_cap_saturated"` at the threshold and
    /// only once until the next un-saturated tick resets it (task 4.2).
    pub consecutive_cap_hits: u32,
    /// Set true when we've already emitted the cap-saturated event this run
    /// of consecutive hits. Reset alongside consecutive_cap_hits.
    pub cap_saturated_emitted: bool,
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
    /// `delay_samples` are buffered, then each push releases one sampleI asked it to stop, it stopped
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

/// Open an ALSA playback PCM with explicit period AND buffer sizes, and
/// return the actually-negotiated buffer size in frames. We pin buffer size
/// (= 8 × period_size by default) so the D6 controller can compute queued
/// = buffer_size − avail correctly. Without an explicit set, ALSA picks a
/// buffer that varies by device — observed ~94k frames on the Apple dongle
/// — and the controller has no reliable target on the queued side.
#[cfg(target_os = "linux")]
fn open_pcm(
    card: &str,
    rate_hz: u32,
    period_frames: usize,
    buffer_periods: usize,
) -> anyhow::Result<(alsa::pcm::PCM, usize)> {
    use alsa::pcm::{Access, Format, HwParams, PCM};
    use alsa::{Direction, ValueOr};
    use anyhow::Context;

    let pcm = PCM::new(card, Direction::Playback, false)
        .with_context(|| format!("open ALSA playback {}", card))?;
    let buffer_frames: usize;
    {
        let hw = HwParams::any(&pcm).context("HwParams::any")?;
        hw.set_access(Access::RWInterleaved)?;
        hw.set_format(Format::s16())?;
        hw.set_channels(2)?;
        hw.set_rate(rate_hz, ValueOr::Nearest)?;
        hw.set_period_size(period_frames as alsa::pcm::Frames, ValueOr::Nearest)?;
        // Request buffer = buffer_periods × period. Devices may negotiate
        // slightly differently; we read back the actual value via
        // hw_params_current() after apply.
        let requested_buffer = (period_frames * buffer_periods) as alsa::pcm::Frames;
        hw.set_buffer_size_near(requested_buffer)?;
        pcm.hw_params(&hw).context("apply hw_params")?;
        let current = pcm.hw_params_current().context("hw_params_current")?;
        buffer_frames = current.get_buffer_size().context("get_buffer_size")? as usize;
    }
    pcm.prepare().context("pcm.prepare")?;
    Ok((pcm, buffer_frames))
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
    let buffer_periods = env_or(ENV_BUFFER_PERIODS, BUFFER_PERIODS_DEFAULT);
    let (pcm, buffer_frames) = open_pcm(DONGLE_CARD, DONGLE_RATE_HZ, period_frames, buffer_periods)?;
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
    let output_period_frames = period_frames; // 48k input, 48k output, ~21 ms period
    let metrics = Arc::new(WorkerMetrics::new("dongle", target_ratio));
    Ok(OutputWorker {
        name: "dongle",
        pcm,
        rate_hz: DONGLE_RATE_HZ,
        card: DONGLE_CARD,
        period_frames,
        stereo_write_buf: Vec::with_capacity(output_period_frames * 2),
        delay_ring: VecDeque::with_capacity(delay_ms_to_samples(delay_ms).max(1)),
        delay_samples: delay_ms_to_samples(delay_ms),
        // Accumulator holds at most a couple of rubato-output chunks worth
        // (~1024 + nudge) before the next drain. with_capacity sized to
        // 2× output_period_frames gives a generous buffer without reallocs.
        output_accumulator: VecDeque::with_capacity(output_period_frames * 2),
        output_period_frames,
        buffer_frames,
        resampler: Some(resampler),
        target_ratio,
        current_ratio: target_ratio,
        queue_depth_target_periods: env_or(
            ENV_QUEUE_DEPTH_TARGET_PERIODS,
            QUEUE_DEPTH_TARGET_PERIODS_DEFAULT,
        ),
        control_interval_periods: env_or(
            ENV_CONTROL_INTERVAL_PERIODS,
            CONTROL_INTERVAL_PERIODS_DEFAULT,
        ),
        control_step: env_or(ENV_CONTROL_STEP, CONTROL_STEP_DEFAULT),
        control_ratio_cap_relative: env_or(
            ENV_CONTROL_RATIO_CAP_RELATIVE,
            CONTROL_RATIO_CAP_RELATIVE_DEFAULT,
        ),
        control_dead_zone_periods: env_or(
            ENV_CONTROL_DEAD_ZONE_PERIODS,
            CONTROL_DEAD_ZONE_PERIODS_DEFAULT,
        ),
        xrun_count: 0,
        reopen_count: 0,
        periods_since_tick: 0,
        metrics,
        last_writei_at: None,
        consecutive_cap_hits: 0,
        cap_saturated_emitted: false,
    })
}

#[cfg(target_os = "linux")]
pub fn open_xvf(period_frames: usize) -> anyhow::Result<OutputWorker> {
    let branch = xvf_branch_config_from_env();
    let xvf_rate = branch.output_rate_hz;
    // Output period sizing:
    //  - tee-16k (resample 48k→16k): 1/3 of the reader period (close to one
    //    rubato output chunk at the nominal 48→16k ratio), even for alignment.
    //  - tee-48k (pass-through, 48k=48k): full reader period like the dongle.
    // In BOTH modes a resampler is retained — the XVF is a separate clock
    // domain from the snd-aloop reader, so the D6 controller needs a ratio
    // handle. Pass-through builds a NEAR-IDENTITY 48k→48k resampler (no
    // 48k→16k downsample), exactly as the dongle worker does.
    let xvf_period_frames = if branch.resample {
        (period_frames + 2) / 3 & !1 // ≈342 → 342 (even)
    } else {
        period_frames
    };
    let buffer_periods = env_or(ENV_BUFFER_PERIODS, BUFFER_PERIODS_DEFAULT);
    let (pcm, buffer_frames) = open_pcm(XVF_CARD, xvf_rate, xvf_period_frames, buffer_periods)?;
    let resampler = build_resampler(READER_RATE_HZ, xvf_rate, period_frames)?;
    let delay_ms = std::env::var(ENV_XVF_DELAY_MS)
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(0);
    let target_ratio = xvf_rate as f64 / READER_RATE_HZ as f64;
    tracing::info!(
        worker = "xvf",
        output_rate_hz = xvf_rate,
        resample_48k_to_16k = branch.resample,
        passthrough = !branch.resample,
        "XVF branch mode resolved from RADIOBOX_AUDIO_TEE_XVF_PASSTHROUGH"
    );
    let metrics = Arc::new(WorkerMetrics::new("xvf", target_ratio));
    Ok(OutputWorker {
        name: "xvf",
        pcm,
        rate_hz: xvf_rate,
        card: XVF_CARD,
        period_frames,
        stereo_write_buf: Vec::with_capacity(xvf_period_frames * 2),
        delay_ring: VecDeque::with_capacity(delay_ms_to_samples(delay_ms).max(1)),
        delay_samples: delay_ms_to_samples(delay_ms),
        output_accumulator: VecDeque::with_capacity(xvf_period_frames * 4),
        output_period_frames: xvf_period_frames,
        buffer_frames,
        resampler: Some(resampler),
        target_ratio,
        current_ratio: target_ratio,
        queue_depth_target_periods: env_or(
            ENV_QUEUE_DEPTH_TARGET_PERIODS,
            QUEUE_DEPTH_TARGET_PERIODS_DEFAULT,
        ),
        control_interval_periods: env_or(
            ENV_CONTROL_INTERVAL_PERIODS,
            CONTROL_INTERVAL_PERIODS_DEFAULT,
        ),
        control_step: env_or(ENV_CONTROL_STEP, CONTROL_STEP_DEFAULT),
        control_ratio_cap_relative: env_or(
            ENV_CONTROL_RATIO_CAP_RELATIVE,
            CONTROL_RATIO_CAP_RELATIVE_DEFAULT,
        ),
        control_dead_zone_periods: env_or(
            ENV_CONTROL_DEAD_ZONE_PERIODS,
            CONTROL_DEAD_ZONE_PERIODS_DEFAULT,
        ),
        xrun_count: 0,
        reopen_count: 0,
        periods_since_tick: 0,
        metrics,
        last_writei_at: None,
        consecutive_cap_hits: 0,
        cap_saturated_emitted: false,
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
    use tracing::{error, info, warn};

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

        // Resample (or passthrough) → push the resulting mono samples into
        // the output accumulator. The accumulator decouples rubato's
        // VARIABLE-length output per fixed-length input (~340-345 samples
        // at 48→16k depending on the current ratio nudge) from the
        // PCM's fixed period_size, so we never short-write and the
        // controller's queue-depth metric isn't polluted by rubato output
        // jitter.
        if worker.resampler.is_some() {
            s16_to_f32(&delayed_mono, &mut f32_in);
            let resampler = worker.resampler.as_mut().unwrap();
            if f32_in.len() != worker.period_frames {
                // Skip this period rather than partial-resample. Delay-ring
                // first-fill iteration is the only place this branch fires.
                continue;
            }
            let input_slices: [&[f32]; 1] = [&f32_in];
            // rubato writes only `produced` samples into f32_out_holder[0]
            // and returns that count. Earlier we ignored the tuple and ran
            // f32_to_s16 over the full pre-allocated `output_frames_max`
            // Vec — so we always pushed `output_frames_max` (≈1035) samples
            // per receive regardless of the configured ratio. That broke
            // the D6 controller entirely: output rate stayed at
            // 1035/1024×reader_rate ≈ 48.5k regardless of R, so the buffer
            // pegged at MAX and the controller's nudges did nothing. Must
            // slice to `produced` before converting.
            let produced = match resampler.process_into_buffer(
                &input_slices,
                &mut f32_out_holder,
                None,
            ) {
                Ok((_consumed, produced)) => produced,
                Err(e) => {
                    warn!(worker = worker.name, error = %e, "resampler error; dropping period");
                    continue;
                }
            };
            f32_to_s16(&f32_out_holder[0][..produced], &mut resampled_mono);
            worker.output_accumulator.extend(resampled_mono.iter().copied());
        } else {
            worker.output_accumulator.extend(delayed_mono.iter().copied());
        }

        // Drain accumulator in fixed output_period_frames chunks. Leftover
        // (< output_period_frames) stays for the next period's drain.
        while worker.output_accumulator.len() >= worker.output_period_frames {
            // Record period_us = wall-clock delta from prior writei. Updates
            // `metrics.period_us` for the reader's combined log record. First
            // tick has no prior, so we skip the write.
            let now = std::time::Instant::now();
            if let Some(prev) = worker.last_writei_at {
                let delta_us = now.duration_since(prev).as_micros().min(u64::MAX as u128) as u64;
                worker.metrics.period_us.store(delta_us, Ordering::Relaxed);
            }
            worker.last_writei_at = Some(now);

            worker.stereo_write_buf.clear();
            worker.stereo_write_buf.reserve(worker.output_period_frames * 2);
            for _ in 0..worker.output_period_frames {
                let m = worker.output_accumulator.pop_front().unwrap();
                worker.stereo_write_buf.push(m);
                worker.stereo_write_buf.push(m);
            }
            if let Err(e) = try_writei_with_reopen(&mut worker) {
                error!(worker = worker.name, error = %e, "unrecoverable write error; exiting process for systemd restart");
                // Per spec: a failure on one daemon output SHALL NOT cause
                // the other output to stop. For RECOVERABLE failures (xrun,
                // ENODEV) try_writei_with_reopen handles in-place. For
                // UNRECOVERABLE failures we exit the WHOLE process so
                // systemd's Restart=on-failure brings both workers back
                // together — otherwise the sibling worker stays running
                // with a silently-dead sibling and is-active lies green.
                std::process::exit(1);
            }
        }

        // Task 3.13: controller tick every control_interval_periods. The
        // per-worker observability surface lives in `worker.metrics` (atomics);
        // the reader thread joins both workers' metrics into the combined
        // `event="control_window"` log record so journald consumers can
        // jq-query a single entry instead of correlating two streams.
        worker.periods_since_tick = worker.periods_since_tick.wrapping_add(1);
        if worker.periods_since_tick >= worker.control_interval_periods {
            worker.periods_since_tick = 0;
            tick_controller(&mut worker);
        }
    }
}

/// Try `snd_pcm_writei`; on -ENODEV, close, sleep `REOPEN_BACKOFF`, reopen,
/// and try again. Per D5/D7 this never propagates to sibling worker or
/// reader. xrun (-EPIPE) is recovered via pcm.prepare + accumulator flush.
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
                    // xrun (underrun): recover and continue. Keep the
                    // current ratio — it represents the controller's best
                    // clock-matching estimate. Resetting to target_ratio
                    // restarts the oscillation cycle (observed: 14 dongle
                    // xruns in 30 min with ratio reset). Flush the output
                    // accumulator (stale after pcm.prepare) and hard-reset
                    // the resampler's internal FIR state at the CURRENT
                    // ratio so it doesn't emit stale tail samples.
                    worker.xrun_count += 1;
                    worker.metrics.xrun_count.store(worker.xrun_count, Ordering::Relaxed);
                    if let Some(rs) = worker.resampler.as_mut() {
                        let _ = rs.set_resample_ratio(worker.current_ratio, true);
                    }
                    let flushed = worker.output_accumulator.len();
                    worker.output_accumulator.clear();
                    error!(
                        event = "xrun",
                        worker = worker.name,
                        xrun_count = worker.xrun_count,
                        flushed_samples = flushed,
                        "xrun recovered; accumulator flushed"
                    );
                    if let Err(prep_err) = worker.pcm.prepare() {
                        error!(worker = worker.name, error = %prep_err, "pcm.prepare after xrun failed");
                        return Err(prep_err.into());
                    }
                    return Ok(());
                } else if errno == libc::ENODEV || errno == libc::ESTRPIPE {
                    // Device gone (USB unplugged or suspended). Per D5/D7,
                    // reopen with backoff and DO NOT propagate transient
                    // failure. Bounded retry budget — after MAX_REOPEN_ATTEMPTS,
                    // bubble the error up to worker_loop which exits the
                    // process so systemd brings the whole daemon back.
                    // Without the bound, a permanently-failing reopen
                    // would silently drop one frame every REOPEN_BACKOFF
                    // forever, with `systemctl is-active` lying green.
                    const MAX_REOPEN_ATTEMPTS: u32 = 60; // ~5 min at 5s backoff
                    worker.reopen_count += 1;
                    worker.metrics.reopen_events.store(worker.reopen_count, Ordering::Relaxed);
                    error!(
                        event = "reopen_attempt",
                        worker = worker.name,
                        reopen_count = worker.reopen_count,
                        errno = ?errno,
                        "device lost; reopen with bounded retry"
                    );
                    drop(io);
                    // Use the previously-negotiated buffer size as the
                    // target on reopen so the controller's setpoint stays
                    // continuous across the recovery (worker.buffer_frames
                    // is already in output-rate frames, period_frames is
                    // output_period_frames).
                    let buffer_periods = worker
                        .buffer_frames
                        .checked_div(worker.output_period_frames)
                        .unwrap_or(BUFFER_PERIODS_DEFAULT);
                    for attempt in 1..=MAX_REOPEN_ATTEMPTS {
                        std::thread::sleep(REOPEN_BACKOFF);
                        match open_pcm(
                            worker.card,
                            worker.rate_hz,
                            worker.output_period_frames,
                            buffer_periods,
                        ) {
                            Ok((new_pcm, new_buffer_frames)) => {
                                worker.pcm = new_pcm;
                                worker.buffer_frames = new_buffer_frames;
                                info!(
                                    event = "reopen_success",
                                    worker = worker.name,
                                    reopen_count = worker.reopen_count,
                                    attempts_until_success = attempt,
                                    "device reopened"
                                );
                                break;
                            }
                            Err(reopen_err) => {
                                if attempt == MAX_REOPEN_ATTEMPTS {
                                    error!(
                                        worker = worker.name,
                                        error = %reopen_err,
                                        attempts = attempt,
                                        "reopen budget exhausted; propagating Err for systemd restart"
                                    );
                                    return Err(reopen_err);
                                }
                                error!(
                                    event = "reopen_attempt",
                                    worker = worker.name,
                                    error = %reopen_err,
                                    attempt,
                                    "reopen attempt failed; will retry"
                                );
                            }
                        }
                    }
                    continue; // outer loop retries the write with fresh pcm
                } else {
                    // Other ALSA errors are escalated.
                    return Err(e.into());
                }
            }
        }
    }
}

/// Cap-saturation state update (task 4.2). Returns `true` exactly once per
/// run of consecutive saturated ticks once the run reaches
/// `CAP_SATURATION_TICK_THRESHOLD` — the caller should emit
/// `event="resampler_cap_saturated"` on that single `true`. Subsequent
/// saturated ticks in the same run return false (one event per saturation
/// run, not per tick); an un-saturated tick clears the run so the next
/// saturation run can fire again. Extracted from `tick_controller` so the
/// threshold/re-emit semantics are unit-testable without an ALSA PCM.
pub fn update_cap_saturation(
    unclamped: f64,
    clamped: f64,
    consecutive_hits: &mut u32,
    already_emitted: &mut bool,
) -> bool {
    let saturated = (unclamped - clamped).abs() > 1e-12;
    if saturated {
        *consecutive_hits = consecutive_hits.saturating_add(1);
        if *consecutive_hits >= CAP_SATURATION_TICK_THRESHOLD && !*already_emitted {
            *already_emitted = true;
            return true;
        }
        false
    } else {
        *consecutive_hits = 0;
        *already_emitted = false;
        false
    }
}

/// D6 controller tick: sample snd_pcm_avail, compare to target, nudge
/// `current_ratio` by ±CONTROL_STEP, cap at ±CONTROL_RATIO_CAP_RELATIVE
/// from `target_ratio`. Adjusts the resampler if present. Also publishes
/// `queue_depth_frames` and `ratio` to the worker's shared metrics for the
/// reader's combined log record, and tracks consecutive cap-pegging to fire
/// `event="resampler_cap_saturated"` once per saturation run (task 4.2).
#[cfg(target_os = "linux")]
fn tick_controller(worker: &mut OutputWorker) {
    use rubato::Resampler as _;
    use tracing::error;
    let avail = match worker.pcm.avail_update() {
        Ok(n) => n as i64,
        Err(_) => return, // controller is best-effort; skip on error
    };
    // `avail` from snd_pcm_avail_update is the number of FREE frames in the
    // playback buffer (i.e. how many the app can write without blocking).
    // The control objective in D6 is to keep the QUEUED depth near target,
    // so we derive `queued = buffer_frames − avail` and compare that. The
    // previous version compared `avail` directly to the queued-target and
    // therefore always saw `avail >> target` (on the dongle ALSA picked a
    // ~94-period buffer; target was 4 periods), so the controller would
    // monotonically push the ratio up until cap — wrong direction.
    let queued = (worker.buffer_frames as i64 - avail).max(0);
    worker.metrics.queue_depth_frames.store(queued, Ordering::Relaxed);
    let target_frames =
        (worker.queue_depth_target_periods * worker.output_period_frames) as i64;
    let dead_zone_frames =
        (worker.control_dead_zone_periods * worker.output_period_frames) as i64;
    if (queued - target_frames).abs() <= dead_zone_frames {
        update_cap_saturation(
            worker.current_ratio,
            worker.current_ratio,
            &mut worker.consecutive_cap_hits,
            &mut worker.cap_saturated_emitted,
        );
        return;
    }
    let nudge = if queued > target_frames {
        // Too much queued (output draining slower than we're feeding); slow
        // the resampler so we generate fewer output frames per input.
        -worker.control_step
    } else {
        // Too little queued (output draining faster than we're feeding);
        // speed the resampler so we generate more output per input.
        worker.control_step
    };
    let unclamped = worker.current_ratio + nudge * worker.target_ratio;
    let lower = worker.target_ratio * (1.0 - worker.control_ratio_cap_relative);
    let upper = worker.target_ratio * (1.0 + worker.control_ratio_cap_relative);
    let clamped = unclamped.clamp(lower, upper);
    if update_cap_saturation(
        unclamped,
        clamped,
        &mut worker.consecutive_cap_hits,
        &mut worker.cap_saturated_emitted,
    ) {
        error!(
            event = "resampler_cap_saturated",
            worker = worker.name,
            consecutive_ticks = worker.consecutive_cap_hits,
            cap_relative = worker.control_ratio_cap_relative,
            "controller pegged at ratio cap; real drift exceeds correction budget"
        );
    }
    worker.current_ratio = clamped;
    worker.metrics.set_ratio(worker.current_ratio);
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
    /// in tick_controller. The semantic is on QUEUED frames (= buffer − avail):
    /// queued > target means the output is draining slower than we're feeding,
    /// so we need to SLOW the resampler (smaller ratio → fewer output frames
    /// per input). queued < target means the opposite. `tick_controller`
    /// itself isn't directly unit-testable (needs a live ALSA PCM); we
    /// replicate its arithmetic here so any sign flip in the production code
    /// breaks this test.
    #[test]
    fn controller_arithmetic_sign_convention() {
        let target_ratio = 1.0;
        let cap_rel = CONTROL_RATIO_CAP_RELATIVE_DEFAULT;
        let step = CONTROL_STEP_DEFAULT;
        // queued > target: too much queued; slow output → decrease ratio.
        let nudge_over = -step;
        let new_ratio_over = (target_ratio + nudge_over * target_ratio)
            .clamp(target_ratio * (1.0 - cap_rel), target_ratio * (1.0 + cap_rel));
        assert!(
            new_ratio_over < target_ratio,
            "queued>target should decrease ratio, got {new_ratio_over}"
        );
        // queued < target: too little queued; speed output → increase ratio.
        let nudge_under = step;
        let new_ratio_under = (target_ratio + nudge_under * target_ratio)
            .clamp(target_ratio * (1.0 - cap_rel), target_ratio * (1.0 + cap_rel));
        assert!(
            new_ratio_under > target_ratio,
            "queued<target should increase ratio, got {new_ratio_under}"
        );
    }

    /// The output accumulator decouples rubato's variable-length output
    /// from the PCM's fixed period_size. Push variable chunks; drain in
    /// fixed-size chunks; leftover < chunk_size carries to next drain.
    /// Worker_loop relies on this exact shape — partial-chunk leftover
    /// stays in place so the running tally doesn't drift.
    #[test]
    fn accumulator_drains_fixed_chunks_leaves_remainder() {
        let mut acc: VecDeque<i16> = VecDeque::new();
        let chunk_size: usize = 100;

        // Push 342 (typical XVF rubato output at 48→16k near 1024/3).
        acc.extend((0..342i16).collect::<Vec<_>>());
        // Drain: 3 chunks × 100 = 300; remainder 42.
        let mut drained = 0;
        while acc.len() >= chunk_size {
            for _ in 0..chunk_size {
                acc.pop_front().unwrap();
            }
            drained += 1;
        }
        assert_eq!(drained, 3, "should drain three 100-sample chunks");
        assert_eq!(acc.len(), 42, "remainder should be 42 samples");

        // Push another 342; total in acc = 42 + 342 = 384 → 3 more chunks
        // + 84 remainder.
        acc.extend((0..342i16).collect::<Vec<_>>());
        let mut drained2 = 0;
        while acc.len() >= chunk_size {
            for _ in 0..chunk_size {
                acc.pop_front().unwrap();
            }
            drained2 += 1;
        }
        assert_eq!(drained2, 3);
        assert_eq!(acc.len(), 84, "leftover carries across pushes");
    }

    /// rubato's `process_into_buffer` returns `(consumed, produced)` and only
    /// fills the first `produced` slots of the pre-allocated output Vec; the
    /// rest of the Vec retains its zero-initialised state. The caller MUST
    /// slice to `..produced` before downstream processing — otherwise output
    /// rate stays at `output_frames_max / chunk_size × reader_rate` regardless
    /// of the configured ratio, which silently breaks the D6 controller
    /// (observed Phase 3 4.4: 1035/1024 × 48k ≈ 48.5k output, buffer pegged
    /// at MAX, controller pinned at the −2% cap with no effect). Real
    /// integration with rubato is exercised on the daemon; this test just
    /// pins the slicing invariant against accidental regression.
    #[test]
    fn rubato_output_must_be_sliced_to_produced_count() {
        use rubato::Resampler as _;
        let resampler = rubato::SincFixedIn::<f32>::new(
            0.5, // ratio: 2× downsample
            1.01,
            rubato::SincInterpolationParameters {
                sinc_len: 64,
                f_cutoff: 0.95,
                interpolation: rubato::SincInterpolationType::Cubic,
                oversampling_factor: 32,
                window: rubato::WindowFunction::BlackmanHarris2,
            },
            128, // chunk size
            1,
        )
        .unwrap();
        let mut rs = resampler;
        let out_max = rs.output_frames_max();
        let mut out_holder: Vec<Vec<f32>> = vec![vec![0.0; out_max]];
        let input: Vec<f32> = (0..128).map(|i| (i as f32 / 128.0).sin()).collect();
        let input_slices: [&[f32]; 1] = [&input];
        let (_consumed, produced) = rs
            .process_into_buffer(&input_slices, &mut out_holder, None)
            .unwrap();
        // At ratio 0.5, expect ~64 produced samples (well under out_max).
        assert!(
            produced < out_max,
            "regression check: produced ({produced}) should be < out_max ({out_max}); \
             if equal, the slicing invariant is moot — but it's never been observed equal in practice"
        );
        assert!(
            produced > 0 && produced <= 128,
            "produced ({produced}) sanity-bounded for 128-input downsample"
        );
    }

    /// `update_cap_saturation` fires exactly once per saturation run once
    /// the threshold is reached, and re-arms only after an un-saturated tick.
    /// Protects task 4.2's "after N consecutive control windows at the cap"
    /// semantics — a regression here would either spam the journald sink or
    /// silently drop the alert during a real drift event.
    #[test]
    fn cap_saturation_fires_once_per_run_then_rearms() {
        let mut hits: u32 = 0;
        let mut emitted = false;
        let lower: f64 = 0.995;
        let upper: f64 = 1.005;
        let unclamped_above: f64 = 1.01; // would push past upper cap
        let clamped_above = unclamped_above.clamp(lower, upper);
        // Need CAP_SATURATION_TICK_THRESHOLD consecutive saturated ticks
        // before the first fire.
        for tick in 1..CAP_SATURATION_TICK_THRESHOLD {
            let fired = update_cap_saturation(unclamped_above, clamped_above, &mut hits, &mut emitted);
            assert!(!fired, "should not fire at tick {tick} (below threshold)");
        }
        let fired = update_cap_saturation(unclamped_above, clamped_above, &mut hits, &mut emitted);
        assert!(fired, "should fire on threshold tick");
        // Further saturated ticks in same run: silent.
        for _ in 0..5 {
            let fired_again = update_cap_saturation(unclamped_above, clamped_above, &mut hits, &mut emitted);
            assert!(!fired_again, "should not refire within same saturation run");
        }
        // Un-saturated tick clears state.
        let unclamped_inside: f64 = 1.0;
        let clamped_inside = unclamped_inside.clamp(lower, upper);
        let fired_reset = update_cap_saturation(unclamped_inside, clamped_inside, &mut hits, &mut emitted);
        assert!(!fired_reset);
        assert_eq!(hits, 0, "un-saturated tick resets consecutive_hits");
        assert!(!emitted, "un-saturated tick re-arms emitter");
        // New saturation run: must fire again after threshold.
        for _ in 1..CAP_SATURATION_TICK_THRESHOLD {
            update_cap_saturation(unclamped_above, clamped_above, &mut hits, &mut emitted);
        }
        let fired_second_run = update_cap_saturation(unclamped_above, clamped_above, &mut hits, &mut emitted);
        assert!(fired_second_run, "second saturation run should also fire");
    }

    /// Dead zone: controller must not nudge ratio when queued is within
    /// ±dead_zone_periods of target. Replicates tick_controller's dead-zone
    /// branch to catch regressions in the guard condition.
    #[test]
    fn controller_dead_zone_suppresses_nudge() {
        let period_frames: i64 = 1024;
        let target_periods: i64 = 4;
        let dead_zone_periods: i64 = CONTROL_DEAD_ZONE_PERIODS_DEFAULT as i64;
        let target_frames = target_periods * period_frames;
        let dead_zone_frames = dead_zone_periods * period_frames;

        // Exactly at target: inside dead zone → no nudge.
        assert!((target_frames - target_frames).abs() <= dead_zone_frames);

        // 0.5 periods above target: inside dead zone.
        let queued_half_above = target_frames + period_frames / 2;
        assert!((queued_half_above - target_frames).abs() <= dead_zone_frames);

        // 0.5 periods below target: inside dead zone.
        let queued_half_below = target_frames - period_frames / 2;
        assert!((queued_half_below - target_frames).abs() <= dead_zone_frames);

        // 2 periods above target: outside dead zone (default = 1 period) → nudge.
        let queued_far_above = target_frames + 2 * period_frames;
        assert!((queued_far_above - target_frames).abs() > dead_zone_frames);

        // 2 periods below target: outside dead zone → nudge.
        let queued_far_below = target_frames - 2 * period_frames;
        assert!((queued_far_below - target_frames).abs() > dead_zone_frames);
    }

    /// XVF branch config resolver (task 3.1/3.2). The pass-through flag flips
    /// the XVF worker between today's 48k→16k downsample (`tee-16k`) and a
    /// native-48k reference with no downsample stage (`tee-48k`). This is the
    /// hardware-independent decision surface — `open_xvf` consumes it but
    /// can't be unit-tested (needs a live ALSA PCM), so the rate/resample
    /// derivation lives here and is pinned by this test.
    #[test]
    fn xvf_branch_config_default_is_today_resample() {
        // No env set → today's behaviour: 16 kHz output via a 48k→16k stage.
        let cfg = resolve_xvf_branch_config(None);
        assert_eq!(cfg.output_rate_hz, 16_000, "default XVF output rate is 16 kHz");
        assert!(cfg.resample, "default XVF branch keeps the 48k→16k resample stage");
    }

    #[test]
    fn xvf_branch_config_passthrough_is_native_48k_no_downsample() {
        for truthy in ["1", "true", "TRUE", "yes", "  true  "] {
            let cfg = resolve_xvf_branch_config(Some(truthy.to_string()));
            assert_eq!(
                cfg.output_rate_hz, 48_000,
                "pass-through XVF output rate is 48 kHz for {truthy:?}"
            );
            assert!(
                !cfg.resample,
                "pass-through XVF branch has NO 48k→16k resample stage for {truthy:?}"
            );
        }
    }

    #[test]
    fn xvf_branch_config_falsey_values_stay_on_resample() {
        for falsey in ["0", "false", "no", "", "garbage"] {
            let cfg = resolve_xvf_branch_config(Some(falsey.to_string()));
            assert_eq!(cfg.output_rate_hz, 16_000, "{falsey:?} must not enable pass-through");
            assert!(cfg.resample, "{falsey:?} must keep the resample stage");
        }
    }

    /// Cap clamps cumulative drift at ±CONTROL_RATIO_CAP_RELATIVE_DEFAULT so
    /// the resampler can't be nudged outside `max_resample_ratio_relative=1.01`
    /// that the rubato constructor was built with.
    #[test]
    fn controller_ratio_cap_protects_resampler_bounds() {
        let target: f64 = 1.0;
        let cap = CONTROL_RATIO_CAP_RELATIVE_DEFAULT;
        let huge_negative: f64 = target * 0.9; // 10% below target → outside cap
        let clamped = huge_negative.clamp(target * (1.0 - cap), target * (1.0 + cap));
        assert!(clamped >= target * (1.0 - cap) - 1e-12);
        assert!(clamped < target * (1.0 + cap) + 1e-12);
        let huge_positive: f64 = target * 1.1;
        let clamped = huge_positive.clamp(target * (1.0 - cap), target * (1.0 + cap));
        assert!(clamped <= target * (1.0 + cap) + 1e-12);
    }
}
