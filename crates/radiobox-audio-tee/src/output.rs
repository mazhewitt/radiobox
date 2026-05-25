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
/// 4 periods × 1024 frames = 4096 frames buffered in ALSA at the
/// equilibrium point of the controller.
pub const DEFAULT_QUEUE_DEPTH_TARGET_PERIODS: usize = 4;

/// Nominal resample ratio (design D6: control loop nudges ±0.5% from this).
pub const NOMINAL_RESAMPLE_RATIO: f64 = 1.0;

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

#[cfg(target_os = "linux")]
pub struct OutputWorker {
    /// Short label used in tracing (e.g. "dongle", "xvf").
    pub name: &'static str,
    /// ALSA playback PCM handle.
    pub pcm: alsa::pcm::PCM,
    /// Output sample rate (Hz). 48_000 for dongle, 16_000 for XVF.
    pub rate_hz: u32,
    /// Scratch buffer for the stereo S16_LE writei call. Mono is
    /// promoted to dual-mono `[m, m]` just before snd_pcm_writei because
    /// both physical PCMs are 2-channel — feeding them mono would force
    /// an extra ALSA `plug` layer per output for no benefit (D5).
    pub stereo_write_buf: Vec<i16>,
    /// Delay ring (task 3.14): mono samples held to enforce the
    /// configured AEC alignment delay on this output (`RADIOBOX_AUDIO_TEE_*
    /// _DELAY_MS` env vars).
    pub delay_ring: VecDeque<i16>,
    /// Configured delay in mono samples; 0 disables the ring (task 3.14).
    pub delay_samples: usize,
    /// Optional rubato resampler (mono → mono at the worker's rate).
    /// `None` for dongle in 3.9 (no nominal conversion); 3.13 adds a
    /// near-identity resampler for adaptive drift correction.
    pub resampler: Option<rubato::SincFixedIn<f32>>,
    /// Current input/output resample ratio. Starts at NOMINAL_RESAMPLE_RATIO
    /// × (output_rate / reader_rate); 3.13's control loop nudges it.
    pub current_ratio: f64,
    /// Target queue depth in periods (task 3.13 controller objective).
    pub queue_depth_target: usize,
    /// Monotonic xrun counter (task 4.1 emits this in structured logs).
    pub xrun_count: u64,
    /// Monotonic reopen-on-ENODEV counter (task 4.1).
    pub reopen_count: u64,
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
    Ok(OutputWorker {
        name: "dongle",
        pcm,
        rate_hz: DONGLE_RATE_HZ,
        stereo_write_buf: Vec::with_capacity(period_frames * 2),
        delay_ring: VecDeque::new(),
        delay_samples: 0,
        // Task 3.9: no rate conversion in the nominal case. Task 3.13
        // wires a near-identity resampler here for adaptive drift control.
        resampler: None,
        current_ratio: NOMINAL_RESAMPLE_RATIO,
        queue_depth_target: DEFAULT_QUEUE_DEPTH_TARGET_PERIODS,
        xrun_count: 0,
        reopen_count: 0,
    })
}

#[cfg(target_os = "linux")]
pub fn open_xvf(period_frames: usize) -> anyhow::Result<OutputWorker> {
    let pcm = open_pcm(XVF_CARD, XVF_RATE_HZ, period_frames)?;
    // 48k → 16k mono resampler. chunk_size = reader-side period (1024 at 48k).
    // Output chunk ≈ 1024 / 3 = 341 mono samples per period.
    let resampler = build_resampler(READER_RATE_HZ, XVF_RATE_HZ, period_frames)?;
    Ok(OutputWorker {
        name: "xvf",
        pcm,
        rate_hz: XVF_RATE_HZ,
        stereo_write_buf: Vec::with_capacity(period_frames * 2),
        delay_ring: VecDeque::new(),
        delay_samples: 0,
        resampler: Some(resampler),
        current_ratio: XVF_RATE_HZ as f64 / READER_RATE_HZ as f64,
        queue_depth_target: DEFAULT_QUEUE_DEPTH_TARGET_PERIODS,
        xrun_count: 0,
        reopen_count: 0,
    })
}

#[cfg(test)]
mod tests {
    // The pure parts of this module live in `promote_dual_mono`, which is
    // Linux-gated because it's a method on OutputWorker (whose ALSA handle
    // can't exist on macOS). Promote logic is exercised end-to-end by the
    // on-Pi integration in task 3.19; here we have nothing portable to test
    // because the whole module is target-os-gated.
}
