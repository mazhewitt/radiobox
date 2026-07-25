"""Radiobox on-device wake-word service.

Captures audio from ALSA (or a fixture WAV), runs OpenWakeWord against the
stream, and on detection POSTs a fixed-window utterance WAV to the orchestrator
``/listen`` endpoint. Configuration is read from the environment; see the
``wakeword-packaging`` spec for the canonical variable list.
"""
from __future__ import annotations

import io
import json
import logging
import math
import os
import queue
import random
import socket
import subprocess
import sys
import tempfile
import threading
import urllib.parse
import time
import tomllib
import wave
from collections import deque
from dataclasses import dataclass, asdict
from pathlib import Path
from typing import Iterator

import numpy as np
import requests
import sounddevice as sd
from openwakeword.model import Model

import wake_clips
from pysilero_vad import SileroVoiceActivityDetector

try:
    from span import new_turn_id, set_turn_id, span as trace_span
except ImportError:
    from src.span import new_turn_id, set_turn_id, span as trace_span

try:
    from turn_policy import (
        ActionKind,
        FirstWindowFacts,
        SecondWindowFacts,
        WavSource,
        decide_after_first_window,
        decide_after_second_window,
    )
except ImportError:
    from src.turn_policy import (
        ActionKind,
        FirstWindowFacts,
        SecondWindowFacts,
        WavSource,
        decide_after_first_window,
        decide_after_second_window,
    )

LOG = logging.getLogger("radiobox.wakeword")

SAMPLE_RATE = 16000
# 80 ms at 16 kHz; OpenWakeWord recommends this chunk size for its predict() loop.
FRAME_SAMPLES = 1280
FRAME_BYTES = FRAME_SAMPLES * 2
DEFAULT_CONFIDENCE = 0.5
DEFAULT_CAPTURE_MS = 4000
DEFAULT_MODEL = "hey_jarvis"
DEFAULT_LISTENING_START_TIMEOUT_S = 0.5
# Same shape as /listening/start — fire-and-forget with a short timeout.
# The orchestrator's watchdog backstops failures, so retrying is wasted.
DEFAULT_LISTENING_CANCEL_TIMEOUT_S = 0.5
DEFAULT_VAD_TAIL_MS = 300
# Lowered 1500 → 1000 → 500: this threshold gates how fast the late-boop
# fires after the user says only "hey jarvis". 500 ms keeps the "go ahead"
# cue snappy; if it ever feels like users get cut off mid-thought, the
# follow-up second-window VAD (DEFAULT_SECOND_WINDOW_NO_SPEECH_MS) gives
# them ~3 s after the boop.
DEFAULT_VAD_NO_SPEECH_MS = 500
# After the late-boop fires, capture re-opens for a second window so the
# user can speak their command in response. The user is explicitly waiting
# for the boop cue here, so allow ~3s before giving up — vs the first
# window's tighter 1s which is tuned to fire the boop quickly when nothing
# follows the wake word.
DEFAULT_SECOND_WINDOW_NO_SPEECH_MS = 3000
DEFAULT_VAD_THRESHOLD = 0.5
# Pre-capture ring buffer depth. Sized to fit the "hey jarvis" wake phrase
# (~600 ms typical) so the dispatched WAV begins right before the wake
# phrase. Trimmed from 1500 → 600 ms to reduce pre-wake radio/chime bleed
# when audio is playing (see .scratch/preroll-radio-bleed-needs-aec — the
# full fix is hardware AEC on the XVF3800). The orchestrator strips the
# wake phrase from the ASR transcript before LLM invocation.
DEFAULT_PREROLL_MS = 600
# Frame duration in milliseconds (FRAME_SAMPLES / SAMPLE_RATE * 1000).
FRAME_MS = (FRAME_SAMPLES * 1000) // SAMPLE_RATE  # 80
# Require sustained continuous speech before the silence-tail endpoint can
# trigger. Filters out brief noise (music fade-out leaking through the mic
# during /listening/start audio duck, throat clearing, breath) so the loop
# doesn't endpoint on a 32-ms blip before the user has actually started
# speaking the command. Set to 0 to restore the old "any chunk counts"
# behaviour.
DEFAULT_VAD_MIN_SPEECH_MS = 200
# voice-reliability/02-vad-short-command-endpointing: a short imperative
# ("stop", "resume") spoken promptly after the wake word can have its speech
# energy sitting mostly (or entirely) in the preroll span, with only a
# fast-decaying tail crossing into the live capture window — too brief to
# satisfy DEFAULT_VAD_MIN_SPEECH_MS's normal 200 ms consecutive-speech gate
# (corpus replay: 2026-07-24 turns 911ce25a "Jarvis, resume" and 0b112f9a
# "Jarvis stop" both showed continuous VAD-positive speech right up to and
# across the preroll/capture boundary, but only 32-96 ms of it landed in the
# live window). When the last `DEFAULT_VAD_PREROLL_BOUNDARY_MS` of the
# preroll was continuously above `vad_threshold` (checked once, before
# window 1 opens — see `preroll_tail_has_speech`), the first window's
# min-speech gate is relaxed to "any single chunk counts" (min_speech_ms=0)
# for that call only — the preroll already supplied the sustained-speech
# evidence min_speech_ms normally requires live. This does NOT touch the
# false-wake corpus (verified: all 6 known 2026-07-24 false-wake clips have
# ZERO post-wake VAD-positive chunks, so the relaxed gate has nothing to
# latch onto) but DOES let some wake-word-only utterances (whose trailing
# "...arvis" decay is acoustically indistinguishable from a real command's
# decay at this boundary) through to dispatch instead of the boop/second-
# window path — a disclosed, accepted trade-off, see the
# vad-short-command-endpointing change proposal for the corpus numbers.
DEFAULT_VAD_PREROLL_BOUNDARY_MS = 96
# silero v5 is fixed at 512 samples per chunk at 16 kHz (32 ms).
VAD_CHUNK_SAMPLES = 512
VAD_CHUNK_MS = (VAD_CHUNK_SAMPLES * 1000) // SAMPLE_RATE  # 32

# --- Capture-loop self-healing (self-healing-unattended-operation epic) ------
# Bounded wait for the next captured chunk. Short relative to
# FREEZE_THRESHOLD_MS so in-process stream-reopen wins the race against the
# container watchdog under a transient xrun/stall. Tuned on UTM/Pi (design O2).
READ_TIMEOUT_S = 1.5
# Reopen back-off when the capture stream stalls or fails to open. Reset to the
# initial value as soon as a stream delivers a chunk; grows (capped) while the
# device stays unavailable so a genuinely-absent device does not busy-loop.
REOPEN_BACKOFF_INITIAL_S = 0.5
REOPEN_BACKOFF_MAX_S = 10.0
# Audio-loop liveness: the loop is considered stalled (→ /health 503) once it
# has started ticking and then goes silent for longer than this. 30 s ≈ 3× the
# ~10 s AEC residual heartbeat cadence, so a single slow iteration never trips
# a false 503 while a real freeze still surfaces within ~30–45 s end to end.
FREEZE_THRESHOLD_MS = 30000

# Monotonic timestamp of the last detect-loop iteration that consumed a chunk,
# written on the frame-consuming thread (run_loop), never in the PortAudio
# callback. `_audio_loop_started` gates the staleness check so a service that
# has not yet entered the loop (warmup, disabled, fixture-in-test) reports
# alive rather than a spurious stall.
_last_audio_loop_ns: int = time.monotonic_ns()
_audio_loop_started: bool = False


def note_audio_loop_tick() -> None:
    """Record that the detect loop just consumed a frame (liveness heartbeat).

    Called once per detect-loop iteration on the frame-consuming thread. A
    single atomic write of a module global; no lock needed (CPython GIL makes
    the int rebind atomic, and the reader tolerates a one-iteration skew).
    """
    global _last_audio_loop_ns, _audio_loop_started
    _last_audio_loop_ns = time.monotonic_ns()
    _audio_loop_started = True


def audio_loop_liveness(enabled: bool) -> tuple[bool, int]:
    """Return (audio_loop_alive, last_tick_ms_ago) for the health snapshot.

    A stalled audio loop is the service failing its core function and is the
    one condition that drives /health to 503. It is deliberately distinct from
    a degraded dependency: when the service is disabled, or the loop has not
    started ticking yet, the loop is reported alive (HTTP 200) regardless of
    elapsed time.
    """
    age_ms = int((time.monotonic_ns() - _last_audio_loop_ns) / 1e6)
    if not enabled or not _audio_loop_started:
        return True, age_ms
    return age_ms <= FREEZE_THRESHOLD_MS, age_ms

CANNED_DIR = Path(os.environ.get("RADIOBOX_CANNED_DIR", "/opt/radiobox/canned"))
ACK_DEVICE = os.environ.get("RADIOBOX_ACK_DEVICE")

# voice-timers §4: chime is played from a separate dir + ALSA sink so it
# doesn't fall back to HDMI (project_pi_audio_three_sinks memory) and so
# it can play concurrently with canned-ack/Piper/resolver sinks.
CHIME_DIR = Path(os.environ.get("RADIOBOX_CHIME_DIR", "/usr/share/radiobox/chimes"))
CHIME_DEVICE = os.environ.get("RADIOBOX_CHIME_DEVICE")
# Auto-silence: cap chime playback at 60s so a forgotten timer can't
# annoy indefinitely (voice-timers §4.3, design.md Risks).
CHIME_AUTO_SILENCE_S = int(os.environ.get("RADIOBOX_CHIME_AUTO_SILENCE_S", "60"))

# wake-speaker-warmup: the timer chime is a NON-WAKE spoken output — it has no
# wake moment for the wake-path warm-up to exploit. When enabled, prepend a
# low-frequency lead-in to the chime so the A10's signal-sensing input gate is
# open before the first beep. Value-gated by the same env flag as the wake path.
WARMUP_ENABLED = os.environ.get("RADIOBOX_WARMUP_ENABLED", "").strip().lower() in {
    "1", "true", "yes", "on"
}
WARMUP_LEAD_IN_MS = int(os.environ.get("RADIOBOX_WARMUP_LEAD_IN_MS", "2000"))
WARMUP_DBFS = float(os.environ.get("RADIOBOX_WARMUP_DBFS", "-42"))
# Spec ceiling (speaker-warmup): the lead-in is the added latency to audible
# output and SHALL NOT exceed 2.5 s. Clamp regardless of the env value.
WARMUP_MAX_LEAD_IN_MS = 2500


def _warmup_lead_in_pcm(rate: int, lead_in_ms: int = None, dbfs: float = None) -> np.ndarray:
    """Band-limited (~40-80 Hz) low-frequency lead-in as int16 mono at `rate`,
    peaking near `dbfs`. Prepended to non-wake audio content (the timer chime)
    so the amplifier's input gate opens before the beep. Deterministic (sum of
    three tones spanning the detector-validated band); short click-free fades.
    Matches the orchestrator/piper lead-in (`tts/src/main.rs`). The duration is
    clamped to the spec's 2.5 s ceiling."""
    lead_in_ms = WARMUP_LEAD_IN_MS if lead_in_ms is None else lead_in_ms
    lead_in_ms = min(lead_in_ms, WARMUP_MAX_LEAD_IN_MS)
    dbfs = WARMUP_DBFS if dbfs is None else dbfs
    n = int(rate * lead_in_ms / 1000)
    if n <= 0:
        return np.zeros(0, dtype=np.int16)
    t = np.arange(n, dtype=np.float64) / rate
    peak = min(1.0, 10.0 ** (dbfs / 20.0))
    tones = (40.0, 55.0, 70.0)
    sig = sum(np.sin(2.0 * np.pi * f * t) for f in tones) * (peak / len(tones))
    fade = max(1, rate // 100)  # ~10 ms
    env = np.ones(n, dtype=np.float64)
    if fade * 2 < n:
        env[:fade] = np.linspace(0.0, 1.0, fade, endpoint=False)
        env[-fade:] = np.linspace(1.0, 0.0, fade, endpoint=False)
    return np.clip(sig * env * 32767.0, -32768, 32767).astype(np.int16)

# pipewire-airplay-zones §3.3 producer cutover. When the PipeWire engine owns
# the card (pipewire_enabled), every voice-feedback cue (canned ack, tick,
# late-boop, timer chime) plays as a PipeWire client via `pw-play` instead of
# the ALSA `aplay`/sounddevice paths. Each stream is tagged
# `media.role=Notification` so the WirePlumber always-kitchen rule pins it to
# the `kitchen` sink — voice feedback must never follow content onto the Onkyo.
# Selected by RADIOBOX_AUDIO_OUT (env_rendering emits `pipewire` when
# pipewire_enabled, else `alsa`/`null` — the rollback path). pw-play reaches the
# engine via the shared socket the Quadlet mounts (PIPEWIRE_RUNTIME_DIR/
# PULSE_SERVER); the legacy ALSA paths stay for the pipewire_enabled=false gate.
AUDIO_OUT = os.environ.get("RADIOBOX_AUDIO_OUT", "alsa").strip().lower()
PIPEWIRE_MODE = AUDIO_OUT == "pipewire"


def _pwplay_command(path: Path, *, volume: float | None = None) -> list[str]:
    """pw-play argv for a voice-feedback WAV. `--media-role=Notification` is the
    property the WirePlumber rule matches to pin the stream to the kitchen sink.
    `volume` (linear 0.0–1.0) is unused today but kept for a future live-duck."""
    cmd = ["pw-play", "--media-role=Notification"]
    if volume is not None:
        cmd.append(f"--volume={volume}")
    cmd.append(str(path))
    return cmd


def load_canned_manifest(canned_dir: Path = CANNED_DIR) -> dict[str, list[Path]]:
    """Load `manifest.toml` and resolve each phrase id to its WAV path.

    Sections (e.g. ``[acks]``, ``[markers]``) become keys mapped to lists of
    existing WAV paths. Missing WAVs trigger a WARN diagnostic and are
    skipped so the loop never crashes on a half-baked image.
    """
    manifest_path = canned_dir / "manifest.toml"
    try:
        with open(manifest_path, "rb") as f:
            data = tomllib.load(f)
    except FileNotFoundError:
        LOG.warning("canned manifest missing at %s; ack disabled", manifest_path)
        return {}
    except Exception as err:  # pragma: no cover - defensive
        LOG.warning("failed to parse canned manifest %s: %s", manifest_path, err)
        return {}

    out: dict[str, list[Path]] = {}
    for section, entries in data.items():
        if not isinstance(entries, dict):
            continue
        paths: list[Path] = []
        for phrase_id in entries:
            wav = canned_dir / f"{phrase_id}.wav"
            if wav.exists():
                paths.append(wav)
            else:
                LOG.warning("canned phrase %s missing at %s", phrase_id, wav)
        out[section] = paths
    return out


_CANNED_PHRASES = load_canned_manifest()
_ACK_PATHS = _CANNED_PHRASES.get("acks", [])


def _build_canned_by_id(canned_dir: Path = CANNED_DIR) -> dict[str, Path]:
    """Flat phrase-id → WAV path lookup, parallel to the section-keyed
    `_CANNED_PHRASES`. Used by the loopback `/play-canned/<id>` endpoint
    so the orchestrator can short-circuit Piper for canonical confirmation
    phrases (e.g. "Playing Radio 4." → `playing_radio_4`).
    """
    manifest_path = canned_dir / "manifest.toml"
    try:
        with open(manifest_path, "rb") as f:
            data = tomllib.load(f)
    except (FileNotFoundError, Exception):
        return {}
    flat: dict[str, Path] = {}
    for section, entries in data.items():
        if not isinstance(entries, dict):
            continue
        for phrase_id in entries:
            wav = canned_dir / f"{phrase_id}.wav"
            if wav.exists():
                flat[phrase_id] = wav
    return flat


_CANNED_BY_ID: dict[str, Path] = _build_canned_by_id()


def play_canned_by_id(phrase_id: str, request_epoch: int = 0) -> bool:
    """Dispatch a canned WAV by id to a background thread on the canned-ack
    sink. Returns True if the id resolved and a thread was spawned, False if
    the id is unknown. Does NOT block on playback — callers (the loopback
    `/play-canned/<id>` handler) must return 202 immediately.

    `request_epoch` is the originating turn's epoch; the playback thread
    re-checks it just before emitting audio so a turn superseded between the
    handler's gate and actual playback is skipped (belt to the handle-kill).
    """
    path = _CANNED_BY_ID.get(phrase_id)
    if path is None:
        return False
    threading.Thread(
        target=_play_wav_blocking,
        args=(path,),
        kwargs={"track_result": True, "request_epoch": request_epoch},
        daemon=True,
        name=f"radiobox-canned-{phrase_id}",
    ).start()
    return True


@dataclass(frozen=True)
class Config:
    enabled: bool
    input_mode: str
    capture_device: str
    fixture_path: Path | None
    model_name: str
    confidence: float
    capture_ms: int
    orchestrator_url: str
    request_timeout_s: float
    listening_start_timeout_s: float
    listening_cancel_timeout_s: float = DEFAULT_LISTENING_CANCEL_TIMEOUT_S
    vad_tail_ms: int = DEFAULT_VAD_TAIL_MS
    vad_no_speech_ms: int = DEFAULT_VAD_NO_SPEECH_MS
    vad_threshold: float = DEFAULT_VAD_THRESHOLD
    vad_min_speech_ms: int = DEFAULT_VAD_MIN_SPEECH_MS
    # voice-reliability/02-vad-short-command-endpointing: see
    # DEFAULT_VAD_PREROLL_BOUNDARY_MS docstring. 0 disables the relaxed-gate
    # check entirely (window 1 always uses the full vad_min_speech_ms gate).
    vad_preroll_boundary_ms: int = DEFAULT_VAD_PREROLL_BOUNDARY_MS
    # voice-reliability/02-vad-short-command-endpointing: prime the live
    # capture VAD with the preroll audio before window 1 opens, instead of
    # starting cold. See `prime_vad_with_preroll`. Default on; the knob
    # exists as an escape hatch if priming ever proves troublesome on real
    # hardware (extra per-wake VAD inference over ~preroll_ms of audio).
    vad_prime_from_preroll: bool = True
    preroll_ms: int = DEFAULT_PREROLL_MS
    # When true, the preroll-rescue path is allowed to fire even when
    # `/listening/start` reports that audio WAS playing. Set on hardware
    # with reliable AEC (e.g. Jabra Chat 50, ReSpeaker XVF3800) where the
    # mic-captured preroll is substantially cleaner than the raw playback
    # signal — the post-wake portion can be trusted to contain only the
    # user's command. Default false preserves UTM-safe behaviour (no AEC,
    # preroll would be radio audio).
    hardware_aec: bool = False
    # defer-speech-ack-with-tick: speech-end tick + deferred speech ack.
    ack_grace_ms: int = 1500
    tick_enabled: bool = True
    tick_volume_db: float = 0.0
    # wake-speaker-warmup: play a quiet warm-up signal at wake detection so the
    # kitchen amplifier's signal-sensing input gate is open before the reply.
    warmup_enabled: bool = False
    # detector-config-hardening: three independent, env-gated false-wake
    # defences. All default OFF (0 / unset / False) so dev VMs and fixtures
    # keep today's single-frame-fires-bare-Model behaviour unless a knob is
    # explicitly set — live tuning (which values, one at a time) is a later,
    # human-driven step (.scratch/wake-false-activation-reduction).
    #
    # Require N consecutive frames above `confidence` before predict() fires
    # (openwakeword's `patience` mechanism). 0 = off (today's single-frame
    # behaviour). Costs up to N * FRAME_MS of wake latency.
    wake_patience: int = 0
    # Constructs the detector Model with Silero VAD gating the trigger
    # pre-fire (`Model(vad_threshold=X)`). 0 = unset/off — bare construction.
    # Distinct from `vad_threshold` above, which gates the POST-wake capture
    # endpoint, not the detector itself.
    wake_detector_vad_threshold: float = 0.0
    # Constructs the detector Model with Speex noise suppression
    # (`Model(enable_speex_noise_suppression=True)`), Linux-only.
    wake_speex_ns: bool = False


def load_config() -> Config:
    def _bool(name: str, default: bool) -> bool:
        raw = os.environ.get(name)
        if raw is None:
            return default
        return raw.strip().lower() in {"1", "true", "yes", "on"}

    def _required(name: str) -> str:
        value = os.environ.get(name)
        if not value:
            raise RuntimeError(f"required env var {name} is unset")
        return value

    input_mode = os.environ.get("RADIOBOX_WAKE_INPUT", "alsa").strip().lower()
    if input_mode not in {"alsa", "fixture"}:
        raise RuntimeError(
            f"RADIOBOX_WAKE_INPUT must be 'alsa' or 'fixture', got {input_mode!r}"
        )

    fixture_path: Path | None = None
    if input_mode == "fixture":
        fixture_path = Path(_required("RADIOBOX_WAKE_FIXTURE_PATH"))

    return Config(
        enabled=_bool("RADIOBOX_WAKE_ENABLED", True),
        input_mode=input_mode,
        capture_device=os.environ.get("RADIOBOX_WAKE_CAPTURE_DEVICE", "default"),
        fixture_path=fixture_path,
        model_name=os.environ.get("RADIOBOX_WAKE_MODEL", DEFAULT_MODEL),
        confidence=float(
            os.environ.get("RADIOBOX_WAKE_CONFIDENCE", str(DEFAULT_CONFIDENCE))
        ),
        capture_ms=int(
            os.environ.get("RADIOBOX_WAKE_CAPTURE_MS", str(DEFAULT_CAPTURE_MS))
        ),
        orchestrator_url=_required("RADIOBOX_ORCHESTRATOR_URL").rstrip("/"),
        # INVARIANT: this read timeout must stay comfortably ABOVE the
        # orchestrator's intent-LLM deadline plus TTS-dispatch headroom
        # (RADIOBOX_INTENT_LLM_DEADLINE_SECS, default 10 — see
        # VoiceConfig::for_intent in crates/radiobox-voice/src/types.rs).
        # If this fires first, the orchestrator's spoken error goes to a
        # closed socket and the turn is silently swallowed (prod incident
        # 2026-07-08, .scratch/voice-turn-mixup/03-*).
        request_timeout_s=float(os.environ.get("RADIOBOX_WAKE_TIMEOUT_S", "30")),
        listening_start_timeout_s=float(
            os.environ.get(
                "RADIOBOX_WAKE_LISTENING_START_TIMEOUT_S",
                str(DEFAULT_LISTENING_START_TIMEOUT_S),
            )
        ),
        listening_cancel_timeout_s=float(
            os.environ.get(
                "RADIOBOX_WAKE_LISTENING_CANCEL_TIMEOUT_S",
                str(DEFAULT_LISTENING_CANCEL_TIMEOUT_S),
            )
        ),
        vad_tail_ms=int(
            os.environ.get("RADIOBOX_WAKE_VAD_TAIL_MS", str(DEFAULT_VAD_TAIL_MS))
        ),
        vad_no_speech_ms=int(
            os.environ.get(
                "RADIOBOX_WAKE_VAD_NO_SPEECH_MS", str(DEFAULT_VAD_NO_SPEECH_MS)
            )
        ),
        vad_threshold=float(
            os.environ.get("RADIOBOX_WAKE_VAD_THRESHOLD", str(DEFAULT_VAD_THRESHOLD))
        ),
        vad_min_speech_ms=int(
            os.environ.get(
                "RADIOBOX_WAKE_VAD_MIN_SPEECH_MS", str(DEFAULT_VAD_MIN_SPEECH_MS)
            )
        ),
        vad_preroll_boundary_ms=int(
            os.environ.get(
                "RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS",
                str(DEFAULT_VAD_PREROLL_BOUNDARY_MS),
            )
        ),
        vad_prime_from_preroll=_bool("RADIOBOX_WAKE_VAD_PRIME_FROM_PREROLL", True),
        preroll_ms=int(
            os.environ.get("RADIOBOX_WAKE_PREROLL_MS", str(DEFAULT_PREROLL_MS))
        ),
        hardware_aec=_bool("RADIOBOX_WAKE_HARDWARE_AEC", False),
        ack_grace_ms=int(os.environ.get("RADIOBOX_ACK_GRACE_MS", "1500")),
        tick_enabled=_bool("RADIOBOX_TICK_ENABLED", True),
        tick_volume_db=float(os.environ.get("RADIOBOX_TICK_VOLUME_DB", "0")),
        warmup_enabled=_bool("RADIOBOX_WARMUP_ENABLED", False),
        wake_patience=_non_negative_int(
            "RADIOBOX_WAKE_PATIENCE",
            int(os.environ.get("RADIOBOX_WAKE_PATIENCE", "0")),
        ),
        wake_detector_vad_threshold=_non_negative_float(
            "RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD",
            float(os.environ.get("RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD", "0")),
        ),
        wake_speex_ns=_bool("RADIOBOX_WAKE_SPEEX_NS", False),
    )


def _non_negative_int(name: str, value: int) -> int:
    """Clamp a negative detector-hardening knob to 0 (off) with a WARN,
    rather than silently propagating a nonsensical negative patience count."""
    if value < 0:
        LOG.warning(
            "%s=%d is negative; treating as disabled (0)", name, value
        )
        return 0
    return value


def _non_negative_float(name: str, value: float) -> float:
    """Float counterpart of `_non_negative_int` for the VAD-threshold knob."""
    if value < 0:
        LOG.warning(
            "%s=%s is negative; treating as disabled (0)", name, value
        )
        return 0.0
    return value


# dBFS floor applied when the R-channel window contains only digital silence
# (mean_sq == 0), preventing log10(0) which would return −inf.
AEC_RESIDUAL_FLOOR_DBFS: float = -120.0


class _AecResidualAccumulator:
    """Rolling sum-of-squares accumulator for the AEC residual (R) channel.

    Updated inside the PortAudio callback; read by residual_rms_dbfs().
    """

    def __init__(self) -> None:
        self.sum_sq: float = 0.0
        self.count: int = 0
        self.has_data: bool = False

    def add(self, samples: np.ndarray) -> None:
        """Fold int16 samples into the rolling accumulator."""
        self.sum_sq += float(np.sum(samples.astype(np.float64) ** 2))
        self.count += len(samples)
        self.has_data = True

    def reset(self) -> None:
        self.sum_sq = 0.0
        self.count = 0
        self.has_data = False


# Module-level accumulator — shared between the PortAudio callback thread and
# the main loop.  Access is non-atomic but the worst case is a slightly stale
# window boundary, which is acceptable for a diagnostic metric.
_aec_residual = _AecResidualAccumulator()


def residual_rms_dbfs() -> float | None:
    """Return the dBFS RMS of the AEC residual window and reset the accumulator.

    Returns None when hardware_aec is False (no stereo capture has run) so the
    caller can suppress log emission on mono hosts.

    Applies AEC_RESIDUAL_FLOOR_DBFS (−120 dB) when the window is digitally
    silent (mean_sq == 0) to avoid log10(0).
    """
    # Snapshot the three fields in a single statement so a concurrent
    # callback's two-store add() (writes sum_sq then count) cannot leave us
    # with an inflated sum_sq paired with a stale count for this RMS read.
    sum_sq, count, has_data = (
        _aec_residual.sum_sq,
        _aec_residual.count,
        _aec_residual.has_data,
    )
    if not has_data:
        return None
    _aec_residual.reset()
    if count == 0 or sum_sq == 0.0:
        return AEC_RESIDUAL_FLOOR_DBFS
    mean_sq = sum_sq / count
    rms = math.sqrt(mean_sq)
    return 20.0 * math.log10(rms / 32768.0)


# Holder for the live capture queue so the wake loop can flush audio that
# buffered DURING an in-flight turn (reify-conversation-entity task 4.1).
# Without this, an impatient user re-asking while a turn is dispatched leaves
# their audio sitting in the drop-oldest queue; once the turn returns the loop
# drains it and it replays as a "ghost wake" → a second turn → two overlapping
# responses. Set by the live `alsa_frames` source; stays `None` in fixture
# mode (the flush is then a safe no-op).
_capture_queue: "queue.Queue | None" = None


def flush_capture_queue() -> int:
    """Drain and discard every frame currently buffered in the live capture
    queue. Returns the count dropped. Called from the per-turn cleanup so
    audio captured during the just-finished turn cannot replay as a ghost
    wake. Frames that arrive AFTER the flush (a genuine new wake spoken once
    the turn is over) are unaffected — the queue keeps filling normally."""
    q = _capture_queue
    if q is None:
        return 0
    dropped = 0
    while True:
        try:
            q.get_nowait()
            dropped += 1
        except queue.Empty:
            break
    if dropped:
        LOG.info(
            "capture flush: dropped %d buffered frame(s) post-turn (ghost-wake guard)",
            dropped,
        )
    return dropped


def alsa_frames(device: str, *, hardware_aec: bool = False) -> Iterator[np.ndarray]:
    """Yield FRAME_SAMPLES-sized int16 mono frames from the given capture device.

    When hardware_aec=True, the stream is opened in stereo (channels=2). The
    L channel is yielded unchanged; the R channel (AEC residual) is folded into
    the module-level _aec_residual accumulator so residual_rms_dbfs() can
    surface it on the periodic logging cadence.
    """
    q: queue.Queue[np.ndarray] = queue.Queue(maxsize=64)
    # Publish the live queue so the wake loop can flush it after each turn
    # (ghost-wake guard). One queue per generator instance for its lifetime.
    global _capture_queue
    _capture_queue = q
    n_channels = 2 if hardware_aec else 1
    # Set by the callback when PortAudio reports an overflow/xrun status. The
    # consumer reacts by tearing down and reopening the stream rather than
    # only logging it — a raised status precedes the 100%-CPU native wedge
    # seen on the shared XVF3800 under loud playback.
    status_flag = threading.Event()

    def _callback(indata, frames, time_info, status):
        if status:
            LOG.warning("input stream status: %s", status)
            status_flag.set()
        # Fold R channel into the rolling residual accumulator (stereo only).
        # Done before the L-channel queue put so callers that immediately read
        # the accumulator after consuming a frame see up-to-date R-channel data.
        if hardware_aec:
            _aec_residual.add(indata[:, 1])
        # Copy L channel to detach from the PortAudio callback buffer.
        samples = indata[:, 0].copy()
        try:
            q.put_nowait(samples)
        except queue.Full:
            # Drop oldest queued chunk to keep the callback non-blocking.
            try:
                q.get_nowait()
            except queue.Empty:
                pass
            q.put_nowait(samples)

    # "default" is meaningful on Linux/ALSA but unknown on macOS CoreAudio;
    # passing None lets PortAudio pick the host API's default input device.
    sd_device = None if not device or device == "default" else device

    pending = np.empty(0, dtype=np.int16)
    reopen_backoff = REOPEN_BACKOFF_INITIAL_S
    first_open = True

    # Outer loop owns the stream lifecycle: (re)open, consume until a stall or
    # status flag, tear down, back off, reopen. The detect loop never exits and
    # the process never needs a restart to recover a stalled capture device.
    while True:
        if not first_open:
            # Rate-limit reopen attempts so a permanently-absent device does
            # not busy-loop. Reset to the initial back-off once a stream
            # actually delivers a chunk (below).
            time.sleep(reopen_backoff)
            reopen_backoff = min(reopen_backoff * 2, REOPEN_BACKOFF_MAX_S)
        first_open = False
        status_flag.clear()

        # A reopen is a discontinuity. Discard any partial frame and any chunks
        # the dying stream's callback queued (including the overflow-era frame
        # that set the status flag) so the fresh stream does not splice stale
        # samples into the first post-reopen frame.
        pending = np.empty(0, dtype=np.int16)
        while True:
            try:
                q.get_nowait()
            except queue.Empty:
                break

        LOG.info(
            "opening capture device %r @ %d Hz (sounddevice=%r)",
            device, SAMPLE_RATE, sd_device,
        )
        try:
            with sd.InputStream(
                device=sd_device,
                samplerate=SAMPLE_RATE,
                channels=n_channels,
                dtype="int16",
                # Let PortAudio/ALSA choose callback block sizes and prefer
                # higher buffering to reduce overflow risk in virtualized
                # audio paths.
                blocksize=0,
                latency="high",
                callback=_callback,
            ):
                while True:
                    if status_flag.is_set():
                        LOG.warning(
                            "capture overflow/xrun status flagged; "
                            "reopening capture stream"
                        )
                        break
                    try:
                        chunk = q.get(timeout=READ_TIMEOUT_S)
                    except queue.Empty:
                        LOG.warning(
                            "no capture frames within %.1fs; "
                            "reopening capture stream",
                            READ_TIMEOUT_S,
                        )
                        break
                    # A delivered chunk means the stream is healthy: reset the
                    # reopen back-off so the next genuine stall starts fresh.
                    reopen_backoff = REOPEN_BACKOFF_INITIAL_S
                    if pending.size:
                        chunk = np.concatenate((pending, chunk))
                    while chunk.size >= FRAME_SAMPLES:
                        yield chunk[:FRAME_SAMPLES]
                        chunk = chunk[FRAME_SAMPLES:]
                    pending = chunk
        except Exception as exc:  # noqa: BLE001 - reopen on any stream error
            LOG.warning(
                "capture stream error (%s); reopening after back-off", exc
            )


def fixture_frames(path: Path) -> Iterator[np.ndarray]:
    """Yield FRAME_SAMPLES-sized int16 mono frames from a 16 kHz mono WAV file."""
    LOG.info("opening fixture WAV %s", path)
    with wave.open(str(path), "rb") as wav:
        if wav.getframerate() != SAMPLE_RATE:
            raise RuntimeError(
                f"fixture sample rate {wav.getframerate()} != required {SAMPLE_RATE}"
            )
        if wav.getnchannels() != 1:
            raise RuntimeError(
                f"fixture must be mono; got {wav.getnchannels()} channels"
            )
        if wav.getsampwidth() != 2:
            raise RuntimeError(
                f"fixture must be int16; got {wav.getsampwidth() * 8}-bit"
            )
        while True:
            raw = wav.readframes(FRAME_SAMPLES)
            if len(raw) < FRAME_BYTES:
                return
            yield np.frombuffer(raw, dtype=np.int16)


def encode_wav(samples_int16: np.ndarray) -> bytes:
    buf = io.BytesIO()
    with wave.open(buf, "wb") as wav:
        wav.setnchannels(1)
        wav.setsampwidth(2)
        wav.setframerate(SAMPLE_RATE)
        wav.writeframes(samples_int16.tobytes())
    return buf.getvalue()


@dataclass(frozen=True)
class FollowUpSignal:
    """The no-wake follow-up signal mirrored from a `/listen` response.

    The orchestrator carries a *duration* (`followup_window_ms`), not an
    absolute deadline: the two boxes keep independent monotonic clocks, so
    the satellite localizes its own deadline as
    ``time.monotonic_ns() + window_ms * 1_000_000`` on receipt (see
    `attach_follow_up_signal` in the orchestrator). ``window_ms`` is only
    meaningful when ``expecting_followup`` is True.
    """

    expecting_followup: bool
    window_ms: int = 0


def parse_follow_up_signal(payload: object) -> FollowUpSignal | None:
    """Pull the follow-up signal out of a `/listen` response body.

    The signal is flattened into the envelope's ``result`` object
    (`attach_follow_up_signal`): ``result.expecting_followup`` /
    ``result.followup_window_ms``. Returns None when the response is not a
    JSON object, carries no result, or omits the signal (an ordinary turn —
    every existing orchestrator build, byte-compatible).
    """
    if not isinstance(payload, dict):
        return None
    result = payload.get("result")
    if not isinstance(result, dict):
        return None
    if not result.get("expecting_followup"):
        return None
    window_ms = result.get("followup_window_ms")
    if not isinstance(window_ms, int) or window_ms <= 0:
        return None
    return FollowUpSignal(expecting_followup=True, window_ms=window_ms)


def dispatch(
    cfg: Config,
    wav_bytes: bytes,
    *,
    confidence: float,
    turn_id: str = "",
    epoch: int = 0,
    source: str = "wakeword",
) -> FollowUpSignal | None:
    """POST a captured WAV to the orchestrator. Failures are logged and dropped.

    Returns the parsed [`FollowUpSignal`] when the response asks the satellite
    to re-arm a no-wake follow-up capture, else None. ``source`` is the
    multipart discriminator: ``"wakeword"`` for a wake-initiated turn,
    ``"follow_up"`` for a no-wake reply captured in an open follow-up window
    (the orchestrator routes the latter through the follow-up resolver and
    never opens a *second* window for it — one hop).
    """
    url = f"{cfg.orchestrator_url}/listen"
    files = [
        ("file", ("capture.wav", wav_bytes, "audio/wav")),
        ("source", (None, source)),
        ("capture_ms", (None, str(cfg.capture_ms))),
        ("wake_confidence", (None, f"{confidence:.4f}")),
        ("wake_model", (None, cfg.model_name)),
    ]
    # Carry this turn's epoch so the orchestrator can stamp it on any
    # /play-canned it dispatches, letting us gate a superseded result.
    # Additive — omitted when unstamped (epoch 0), keeping the request
    # byte-identical to the pre-epoch contract for old orchestrators.
    if epoch > 0:
        files.append(("epoch", (None, str(epoch))))
    headers = {}
    if turn_id:
        headers["X-Radiobox-Turn"] = turn_id

    with trace_span("wake.dispatch", {"endpoint": "/listen"}):
        try:
            resp = requests.post(
                url, files=files, headers=headers, timeout=cfg.request_timeout_s
            )
        except requests.RequestException as err:
            LOG.warning("dispatch to %s failed: %s", url, err)
            return None
        if resp.status_code >= 400:
            LOG.warning(
                "dispatch to %s returned HTTP %d: %s",
                url,
                resp.status_code,
                resp.text[:200],
            )
            return None
        LOG.info("dispatch to %s ok (HTTP %d)", url, resp.status_code)
        try:
            return parse_follow_up_signal(resp.json())
        except ValueError:
            # Non-JSON / empty body (old orchestrator, or a non-result
            # response): no follow-up, exactly today's behaviour.
            return None


class _ResultSuperseded(Exception):
    """Raised internally when tracked RESULT playback was killed by a
    superseding wake, so the backend fallback ladder stops instead of
    replaying the (now-stale) result on the next backend."""


def _run_playback_command(command, *, track_result: bool) -> None:
    """Run a playback subprocess. Untracked (cues): `subprocess.run` with
    `check=True` — a non-zero exit raises `CalledProcessError` so the caller
    falls through to the next backend, exactly as before. Tracked (results):
    a `Popen` registered in the result slot (killing any prior result) so a
    superseding wake can stop it; a kill (negative returncode) raises
    `_ResultSuperseded` to halt the ladder, a positive exit raises
    `CalledProcessError` to fall through."""
    if not track_result:
        subprocess.run(
            command, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE
        )
        return
    global _result_process
    # Spawn AND register under the lock so a concurrent stop_result_playback()
    # (from a superseding wake) cannot slip between Popen and registration and
    # leave this process unkillable. Popen is a fast fork/exec; holding the
    # lock across it only briefly blocks a racing stop, which then sees the
    # registered proc and kills it.
    with _result_lock:
        if _result_process is not None and _result_process.poll() is None:
            _result_process.kill()
        proc = subprocess.Popen(
            command, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE
        )
        _result_process = proc
    try:
        proc.wait()
    finally:
        with _result_lock:
            if _result_process is proc:
                _result_process = None
    rc = proc.returncode
    if rc is not None and rc < 0:
        raise _ResultSuperseded()
    if rc:
        raise subprocess.CalledProcessError(rc, command)


def _play_wav_blocking(
    path: Path, *, track_result: bool = False, request_epoch: int = 0
) -> None:
    # `track_result=True` (result/canned-ack playback) registers the active
    # backend in the killable result slot so a superseding wake stops it
    # mid-playback; cues leave it False and behave byte-for-byte as before.
    global _result_sd_active
    try:
        # Pre-play gate: re-check the epoch at the moment we are about to
        # produce audio (this runs on the playback daemon thread, spawned
        # AFTER the HTTP handler's gate). A wake that superseded this result
        # between the handler check and here advanced the active epoch — skip
        # it before a single sample is emitted, rather than relying solely on
        # the mid-playback handle kill. Closes the gate→spawn→play race.
        if request_epoch > 0 and request_epoch < get_active_epoch():
            raise _ResultSuperseded()
        # §3.3 PipeWire cutover: play as a graph client via pw-play, tagged
        # media.role=Notification (pinned to kitchen by WirePlumber). No
        # ALSA/dmix fallback chain here — under PipeWire the engine owns the
        # card and the legacy paths can't open it. Best-effort.
        if PIPEWIRE_MODE:
            try:
                _run_playback_command(_pwplay_command(path), track_result=track_result)
            except (FileNotFoundError, subprocess.CalledProcessError) as err:
                LOG.warning("voice-feedback pw-play failed: %s", err)
            return

        # When RADIOBOX_ACK_DEVICE is set, prefer aplay with the explicit
        # ALSA alias (typically a dmix-backed PCM that can mix with the
        # resolver's mpv stream). Sounddevice's default-device path can
        # "succeed" without actually emitting audio when mpv is concurrently
        # holding a single-stream PCM (UTM evidence, 2026-05-12). The Pi
        # production path uses plug_XVF3800 here and works either way.
        if ACK_DEVICE:
            command = ["aplay", "-q", "-D", ACK_DEVICE, str(path)]
            try:
                _run_playback_command(command, track_result=track_result)
                return
            except (FileNotFoundError, subprocess.CalledProcessError) as err:
                LOG.warning("canned-ack aplay (-D %s) failed: %s", ACK_DEVICE, err)
                # Fall through to sounddevice as a last resort.

        try:
            with wave.open(str(path), "rb") as wf:
                frames = wf.readframes(wf.getnframes())
                arr = np.frombuffer(frames, dtype=np.int16)
                wav_rate = wf.getframerate()
            # Match the device's native sample rate (see chime path for
            # rationale). Without this, PortAudio refuses to open the C50's
            # 48 kHz stream when the WAV is 16 kHz / 22 kHz.
            device_rate = _device_default_samplerate()
            play_arr = arr
            play_rate = wav_rate
            if device_rate and device_rate != wav_rate:
                play_arr = _resample_to_int16(arr, wav_rate, device_rate)
                play_rate = device_rate
            if track_result:
                with _result_lock:
                    _result_sd_active = True
            sd.play(play_arr, samplerate=play_rate)
            sd.wait()
            if track_result:
                # `stop_result_playback` clears the flag when it interrupts
                # us via `sd.stop()`; a cleared flag here means superseded —
                # do not fall through to the aplay backend (which would
                # replay the stale result).
                with _result_lock:
                    superseded = not _result_sd_active
                    _result_sd_active = False
                if superseded:
                    raise _ResultSuperseded()
            return
        except _ResultSuperseded:
            raise
        except Exception as err:
            LOG.warning("canned-ack playback via sounddevice failed: %s", err)

        # Final fallback: aplay with no -D (use ALSA default).
        command = ["aplay", "-q", str(path)]
        try:
            _run_playback_command(command, track_result=track_result)
        except (FileNotFoundError, subprocess.CalledProcessError) as err:
            LOG.warning("canned-ack aplay (default) fallback failed: %s", err)
    except _ResultSuperseded:
        LOG.info("result playback superseded by a newer turn; stopped")


_BOOP_MISSING_WARNED = False


def play_late_boop() -> None:
    """Play the late-boop "still listening?" cue (unified-barge-in).

    Fires on the no-speech bail branch — the user said the wake word but
    nothing followed. Non-blocking: spawns a background thread so the loop
    can re-arm the wake detector before the WAV drains.

    If the manifest has no `boop` entry, logs WARN once and returns —
    the no-speech bail proceeds without the cue rather than crash.
    """
    global _BOOP_MISSING_WARNED
    path = _CANNED_BY_ID.get("boop")
    if path is None:
        if not _BOOP_MISSING_WARNED:
            LOG.warning(
                "boop cue missing from canned manifest; "
                "no-speech bail will return to listening without audible cue"
            )
            _BOOP_MISSING_WARNED = True
        return
    threading.Thread(
        target=_play_wav_blocking,
        args=(path,),
        daemon=True,
        name="radiobox-late-boop",
    ).start()


def late_boop_available() -> bool:
    """True iff the late-boop WAV is loadable. When False, the second VAD
    window is suppressed and the satellite POSTs `/listening/cancel`
    immediately on the first-window no-speech bail (per
    playback-intent-state-machine wake-word-loop spec).
    """
    return _CANNED_BY_ID.get("boop") is not None


_DIDNT_CATCH_THAT_MISSING_WARNED = False


def play_didnt_catch_that() -> None:
    """Play the "I didn't catch that" cue on a VAD double-bail
    (voice-reliability/02-vad-short-command-endpointing).

    Fires only from the after-boop second window's give-up branch — i.e.
    only ever reached in `alsa` mode (the second window itself is never
    opened in `fixture` mode, so this path is naturally silent there too,
    mirroring the boop's fixture-mode silence). Non-blocking, same
    failure-tolerance as the boop: a missing manifest entry logs WARN once
    and returns rather than crashing the loop.
    """
    global _DIDNT_CATCH_THAT_MISSING_WARNED
    path = _CANNED_BY_ID.get("i-didnt-catch-that")
    if path is None:
        if not _DIDNT_CATCH_THAT_MISSING_WARNED:
            LOG.warning(
                "i-didnt-catch-that cue missing from canned manifest; "
                "double no-speech bail will return to listening silently"
            )
            _DIDNT_CATCH_THAT_MISSING_WARNED = True
        return
    threading.Thread(
        target=_play_wav_blocking,
        args=(path,),
        daemon=True,
        name="radiobox-didnt-catch-that",
    ).start()


def post_listening_cancel(cfg: "Config", token: object | None) -> bool:
    """POST `/listening/cancel` to release the orchestrator's listen
    window when the satellite gives up without dispatching `/listen`.

    Fire-and-forget with a short timeout. `token` is the `listen_token`
    captured from the matching `/listening/start` response (or None if
    not captured). Failures (orchestrator unreachable, non-2xx) are
    logged at WARN; the caller continues the wake loop regardless. The
    orchestrator's watchdog backstops the no-cancel case.

    Returns True on 2xx, False on any failure (for tests; the wake loop
    itself never branches on the return value).
    """
    url = f"{cfg.orchestrator_url}/listening/cancel"
    body: dict = {}
    if token is not None:
        body["token"] = token
    try:
        response = requests.post(
            url, json=body, timeout=cfg.listening_cancel_timeout_s
        )
        response.raise_for_status()
        return True
    except requests.RequestException as err:
        LOG.warning("listening_cancel_failed url=%s err=%s", url, err)
        return False


# defer-speech-ack-with-tick: speech-end tick + deferred speech ack -------
#
# Replaces the old eager `play_canned_ack()` (which fired the ack at speech-end
# and produced audible overlap with fast canned results / long silence on slow
# LLM turns). New model:
#  1. `play_tick(cfg)` — fires immediately on speech-end ("got it" cue).
#  2. `schedule_deferred_ack(grace_ms)` — schedules the random ack WAV to play
#      at +grace_ms IF no result-bearing dispatch (/play-canned, /say) arrives
#      first; cancel_pending_ack() is called from those handlers.
#
# Single-pending model: concurrent turns are not a real scenario on this
# kitchen Pi (one mic, one wake loop), so one pending ack is enough.
_pending_ack_lock = threading.Lock()
_pending_ack_timer: threading.Timer | None = None
# Set by the timer body when the ack actually starts playing. cancel_pending_ack
# uses None vs not-None to distinguish a pre-fire cancel (logs
# `ack.cancelled_by_result`) from a cancel arriving while the ack is mid-play
# (logs `ack.fired_then_result_inside_window` for post-deploy threshold tuning).
_pending_ack_fire_ts: float | None = None
# Captured at schedule time so cancel/fire telemetry can correlate with the
# orchestrator-side span — the /play-canned/<id> HTTP handler that calls
# cancel_pending_ack has no view of the turn_id directly.
_pending_ack_turn_id: str = ""


def _select_ack_path() -> Path | None:
    """Uniform random pick over the loaded [acks] WAVs, or None if empty."""
    if not _ACK_PATHS:
        return None
    return random.choice(_ACK_PATHS)


def _play_tick_blocking(path: Path, volume_db: float) -> None:
    """Play the tick WAV with optional dB gain applied to the PCM.

    `volume_db` is a dB gain in the standard convention: positive louder,
    negative quieter, 0 = baked level. At 0 we hand the file straight to
    `_play_wav_blocking` (same aplay/sounddevice fallback as canned-ack).
    Otherwise we scale int16 samples in-process and play a temp WAV
    through the same chain so the ALSA sink selection stays identical.
    Positive gain past the baked headroom (baked is already -3 dB vs the
    boop) will clip at int16 full scale.
    """
    try:
        if abs(volume_db) < 1e-6:
            _play_wav_blocking(path)
            return
        import tempfile
        with wave.open(str(path), "rb") as wf:
            n = wf.getnframes()
            rate = wf.getframerate()
            ch = wf.getnchannels()
            samp = wf.getsampwidth()
            raw = wf.readframes(n)
        scale = 10.0 ** (volume_db / 20.0)
        arr = (np.frombuffer(raw, dtype=np.int16).astype(np.float64) * scale)
        scaled = np.clip(arr, -32768, 32767).astype(np.int16)
        with tempfile.NamedTemporaryFile(suffix=".wav", delete=False) as f:
            tmp_path = Path(f.name)
        try:
            with wave.open(str(tmp_path), "wb") as wf:
                wf.setnchannels(ch)
                wf.setsampwidth(samp)
                wf.setframerate(rate)
                wf.writeframes(scaled.tobytes())
            _play_wav_blocking(tmp_path)
        finally:
            try:
                tmp_path.unlink()
            except OSError:
                pass
    except Exception as err:
        LOG.warning("tick.playback_failed err=%s", err)


def play_tick(cfg: Config) -> None:
    """Fire-and-forget speech-end tick on the canned-ack ALSA sink.

    No-op when `RADIOBOX_TICK_ENABLED=false` or when the tick asset is
    missing from the canned manifest (logs nothing in the missing case —
    operators can spot it via the warning emitted at manifest load time).
    """
    if not cfg.tick_enabled:
        return
    path = _CANNED_BY_ID.get("tick")
    if path is None:
        return
    threading.Thread(
        target=_play_tick_blocking,
        args=(path, cfg.tick_volume_db),
        daemon=True,
        name="radiobox-tick",
    ).start()


def _fire_deferred_ack(timer_ref: threading.Timer) -> None:
    """Timer body for the deferred ack. Bails if a cancel has cleared us
    out of the pending slot between Timer scheduling and this body running
    (closes the race where cancel arrives milliseconds before the OS fires
    the timer)."""
    global _pending_ack_fire_ts, _pending_ack_timer
    path = _select_ack_path()
    if path is None:
        return
    with _pending_ack_lock:
        if _pending_ack_timer is not timer_ref:
            return
        _pending_ack_fire_ts = time.monotonic()
        turn_id = _pending_ack_turn_id
    LOG.info("ack.fired_deferred path=%s turn_id=%s", path.name, turn_id)
    try:
        _play_wav_blocking(path)
    except Exception as err:
        LOG.warning("ack.fire_failed err=%s turn_id=%s", err, turn_id)
    finally:
        # Clear stale fire_ts so a much-later cancel doesn't mis-log a huge
        # elapsed_ms as `fired_then_result_inside_window`.
        with _pending_ack_lock:
            if _pending_ack_timer is timer_ref:
                _pending_ack_timer = None
                _pending_ack_fire_ts = None


def schedule_deferred_ack(grace_ms: int, turn_id: str = "") -> None:
    """Arm a single-shot Timer to fire a random ack WAV after `grace_ms`.

    Cancels any prior pending fire first (cancel-and-rearm). `turn_id` is
    captured so the cancel/fire telemetry can correlate with the
    orchestrator-side span (the /play-canned HTTP handler has no turn_id
    of its own). No-op when [acks] is empty (manifest not loaded).
    """
    global _pending_ack_timer, _pending_ack_fire_ts, _pending_ack_turn_id
    if not _ACK_PATHS:
        return
    holder: dict[str, threading.Timer] = {}

    def _body() -> None:
        _fire_deferred_ack(holder["timer"])

    with _pending_ack_lock:
        if _pending_ack_timer is not None:
            _pending_ack_timer.cancel()
        _pending_ack_fire_ts = None
        _pending_ack_turn_id = turn_id
        timer = threading.Timer(grace_ms / 1000.0, _body)
        holder["timer"] = timer
        timer.daemon = True
        timer.name = "radiobox-deferred-ack"
        _pending_ack_timer = timer
        timer.start()
    LOG.debug("ack.scheduled grace_ms=%d turn_id=%s", grace_ms, turn_id)


def cancel_pending_ack(reason: str) -> None:
    """Cancel the pending deferred-ack timer if one is armed. Idempotent.

    Logs `ack.cancelled_by_result` when the cancel arrived before the
    timer fired; `ack.fired_then_result_inside_window` (with elapsed-ms
    since the ack started playing) when the timer had already fired —
    the post-deploy threshold-tuning signal called out in the design.
    """
    global _pending_ack_timer, _pending_ack_fire_ts, _pending_ack_turn_id
    with _pending_ack_lock:
        timer = _pending_ack_timer
        fire_ts = _pending_ack_fire_ts
        turn_id = _pending_ack_turn_id
        if timer is None:
            return
        timer.cancel()
        _pending_ack_timer = None
        _pending_ack_fire_ts = None
        _pending_ack_turn_id = ""
    if fire_ts is None:
        if reason == "orchestrator_speech":
            # Distinct event from `ack.cancelled_by_result` so the
            # Piper-fallback suppression path is greppable on its own
            # (see cancel-deferred-ack-on-piper-fallback change).
            LOG.info(
                "ack.cancelled_by_orchestrator_speech turn_id=%s", turn_id
            )
        else:
            LOG.info(
                "ack.cancelled_by_result reason=%s turn_id=%s", reason, turn_id
            )
    else:
        elapsed_ms = (time.monotonic() - fire_ts) * 1000.0
        LOG.info(
            "ack.fired_then_result_inside_window reason=%s elapsed_ms=%d turn_id=%s",
            reason,
            int(elapsed_ms),
            turn_id,
        )


# voice-timers §4.2/4.3 — chime playback (interruptible, distinct sink) ----

# State protecting the chime backend so /chime/stop can interrupt
# /chime/start mid-playback. Two backends are tried in order:
#  1. sounddevice (PortAudio) — matches the canned-ack working path on
#     Pi (where dmix-via-aplay is silently broken — see voice-timers
#     follow-up). Audible without going through the dmix layer.
#  2. aplay subprocess (CHIME_DEVICE alias) — fallback for environments
#     where PortAudio isn't available or fails to open the device.
_chime_lock = threading.Lock()
_chime_process: subprocess.Popen | None = None

# --- Conversation epoch mirror (reify-conversation-entity) ---------------
# The orchestrator's `Conversation` owns the per-turn epoch (the
# override/liveness axis: a higher epoch supersedes a lower one). It is
# minted at `/listening/start` and echoed down to us; we mirror the LATEST
# active epoch here so the loopback `/play-canned/<id>` handler — which runs
# on the HTTP server thread, NOT the capture loop — can drop a result whose
# turn has already been superseded, without a round-trip. `0` means "no
# epoch yet" (boot, or an old orchestrator that doesn't send one) and never
# gates. The capture loop sets this synchronously on every `/listening/start`
# response, so it is always the newest turn's epoch.
_epoch_lock = threading.Lock()
_active_epoch: int = 0

# In-flight RESULT (canned-ack) playback handle, generalising the chime's
# `_chime_process` slot to result audio so a superseding wake can stop a
# stale turn's answer mid-playback (reify-conversation-entity, "at most one
# response reaches the speaker"). Two backends to cover: a subprocess
# (pw-play / aplay) tracked as a `Popen`, and the sounddevice path tracked
# by a flag (interrupted via `sd.stop()`). Cue playback (boop/tick/ack) does
# NOT register here — only `play_canned_by_id` result audio is killable, so a
# supersede never silences a cue and a cue never silences a result.
_result_lock = threading.Lock()
_result_process: subprocess.Popen | None = None
_result_sd_active: bool = False


def stop_result_playback() -> bool:
    """Stop any in-flight result (canned-ack) playback. Best-effort and
    idempotent — a no-op when nothing is playing. Returns True if it
    actually interrupted something. Called when a superseding wake advances
    the active epoch (the stale turn's answer must not play over the new
    turn) and when a fresh result starts."""
    global _result_process, _result_sd_active
    stopped = False
    with _result_lock:
        if _result_process is not None and _result_process.poll() is None:
            _result_process.kill()
            stopped = True
        _result_process = None
        if _result_sd_active:
            try:
                sd.stop()
                stopped = True
            except Exception as err:  # pragma: no cover - backend-specific
                LOG.debug("sd.stop during result-supersede failed: %s", err)
            _result_sd_active = False
    return stopped


# wake-speaker-warmup: a second killable playback slot, independent of the
# result slot. The warm-up is a quiet band-limited signal played into the
# kitchen sink at wake detection so the A10's signal-sensing line-in gate is
# open by the time the spoken reply arrives (root-caused 2026-07-10). It is a
# cue (never a "result"), but unlike boop/tick it is long-running (~8 s) and so
# must be interruptible: stopped when the result dispatches or when audio was
# already playing, and otherwise left to end at its natural asset length.
_warmup_lock = threading.Lock()
_warmup_process: subprocess.Popen | None = None
_warmup_started_ns: int | None = None
_WARMUP_MISSING_WARNED = False


def _reap_warmup(proc: subprocess.Popen) -> None:
    """Wait for a warm-up process to end at its natural asset length, then
    clear the slot iff it is still the active one (a superseding start, or a
    stop_warmup(), may already have replaced/cleared it)."""
    global _warmup_process, _warmup_started_ns
    try:
        proc.wait()
    finally:
        with _warmup_lock:
            if _warmup_process is proc:
                _warmup_process = None
                _warmup_started_ns = None


def start_warmup(cfg: "Config") -> None:
    """Begin the amplifier input-gate warm-up: fire-and-forget, killable.

    No-op when disabled, off the PipeWire path (the warm-up is a pw-play /
    kitchen-sink concept; the ALSA rollback path has no shared sink to warm),
    or when the asset is missing (warned once). Spawns `pw-play` as a
    background process registered in `_warmup_process` so `stop_warmup()` can
    end it early; a reaper thread clears the slot when it ends naturally. The
    calling thread never blocks on playback."""
    global _warmup_process, _warmup_started_ns, _WARMUP_MISSING_WARNED
    if not cfg.warmup_enabled:
        return
    if not PIPEWIRE_MODE:
        return
    path = _CANNED_BY_ID.get("warmup")
    if path is None:
        if not _WARMUP_MISSING_WARNED:
            LOG.warning("warmup cue missing from canned manifest; warm-up disabled")
            _WARMUP_MISSING_WARNED = True
        return
    # This runs on the wake hot path (`run_loop`'s bare `while True`), so it
    # must never raise: a warm-up glitch must not lose the wake turn itself.
    try:
        with _warmup_lock:
            # A superseding wake could have left a prior warm-up running; kill it.
            # wake-warmup-boop-race (retry-amplification): if that prior
            # poke was STILL RUNNING, the new process is a continuation of
            # the same continuous signal into the kitchen sink — the amp
            # gate's open-progress is cumulative from the FIRST start, so
            # `_warmup_started_ns` must be PRESERVED. Resetting it here would
            # make every rapid re-wake ("took a few goes") pay a fresh full
            # gate-open lead-in before its boop, even though the gate has
            # had signal the whole time. Only stamp fresh when there was no
            # prior warm-up in flight (already ended, or none existed).
            prior_still_running = (
                _warmup_process is not None and _warmup_process.poll() is None
            )
            if prior_still_running:
                _warmup_process.kill()
            proc = subprocess.Popen(
                _pwplay_command(path),
                stdout=subprocess.DEVNULL,
                stderr=subprocess.PIPE,
            )
            _warmup_process = proc
            if not prior_still_running:
                _warmup_started_ns = time.monotonic_ns()
        threading.Thread(
            target=_reap_warmup, args=(proc,), daemon=True, name="radiobox-warmup-reap"
        ).start()
        LOG.info("warmup.started asset=%s", path.name)
    except Exception as err:  # never let a warm-up failure drop the wake turn
        LOG.warning("warmup start failed: %s", err)
        with _warmup_lock:
            _warmup_process = None
            _warmup_started_ns = None


def stop_warmup() -> bool:
    """Kill an in-flight warm-up. Best-effort and idempotent — a no-op when
    nothing is warming or it already ended at its natural length. Returns True
    iff it interrupted a running process. Called when the result playback
    dispatches (canned or piper) and when `/listening/start` reports audio was
    already playing (the gate is already open)."""
    global _warmup_process, _warmup_started_ns
    with _warmup_lock:
        proc = _warmup_process
        if proc is None or proc.poll() is not None:
            return False
        proc.kill()
        _warmup_process = None
        _warmup_started_ns = None
    LOG.info("warmup.stopped")
    return True


def warmup_gate_wait_ns() -> int:
    """wake-warmup-boop-race: how long (monotonic ns) an audible cue that
    depends on the amp gate being open must still wait for a warm-up that is
    currently in flight.

    Returns 0 — no wait — on every "warm" path: no warm-up was started
    (disabled/off-pipewire/asset missing), it already stopped (audio was
    already playing, so the gate was already open — see `stop_warmup`), or it
    already ended at its natural asset length. Only a warm-up that is STILL
    RUNNING (a cold turn: the gate was closed at wake detection and the poke
    is still opening it) yields a positive wait, capped at the elapsed time
    since it started up to the spec's gate-open lead-in ceiling
    (`WARMUP_LEAD_IN_MS`, clamped to `WARMUP_MAX_LEAD_IN_MS`) — the same
    lead-in the speaker-warmup spec already uses to model how long the A10's
    signal-sense gate takes to open (see `_warmup_lead_in_pcm`).
    """
    with _warmup_lock:
        proc = _warmup_process
        started_ns = _warmup_started_ns
    if proc is None or proc.poll() is not None or started_ns is None:
        return 0
    lead_in_ms = min(WARMUP_LEAD_IN_MS, WARMUP_MAX_LEAD_IN_MS)
    deadline_ns = started_ns + lead_in_ms * 1_000_000
    remaining_ns = deadline_ns - time.monotonic_ns()
    return max(0, remaining_ns)


def set_active_epoch(epoch: int) -> None:
    """Record the latest per-turn epoch pushed down from `/listening/start`.
    When the epoch ADVANCES (a new turn supersedes the prior one), stop any
    still-playing result from the superseded turn."""
    global _active_epoch
    with _epoch_lock:
        advanced = epoch > _active_epoch
        _active_epoch = epoch
    if advanced:
        stop_result_playback()


def get_active_epoch() -> int:
    """The latest active epoch the satellite has mirrored (0 = none yet)."""
    with _epoch_lock:
        return _active_epoch


# No-wake follow-up arm. A wake-initiated dispatch whose `/listen` response
# carries `expecting_followup` arms a one-shot follow-up window: the next
# `run_loop` iteration drives a no-wake VAD capture (no OpenWakeWord) bounded
# by the localized deadline. The arm is written off-thread (the alsa wake
# dispatch runs on a daemon thread so the loop stays responsive for barge-in)
# and read by the loop, so it lives under a lock. `listen_token` is mirrored
# separately (the dispatch thread does not have it) so the follow-up window
# can POST `/listening/cancel` on a silent timeout.
_follow_up_lock = threading.Lock()
_pending_follow_up: "FollowUpArm | None" = None
_current_listen_token: object | None = None


@dataclass(frozen=True)
class FollowUpArm:
    """A pending no-wake follow-up window the loop must drive next iteration."""

    deadline_ns: int
    epoch: int


def arm_follow_up(signal: "FollowUpSignal | None", *, epoch: int) -> None:
    """Arm a follow-up window from a dispatch's response signal.

    No-op when ``signal`` is None / not expecting a follow-up. Called by the
    wake dispatch (sync in fixture mode, on the daemon thread in alsa mode);
    NOT by the follow-up window itself — a `source=follow_up` reply is one
    hop and must never arm a further window even if a response were to leak
    the flag.
    """
    if signal is None or not signal.expecting_followup:
        return
    deadline_ns = time.monotonic_ns() + signal.window_ms * 1_000_000
    global _pending_follow_up
    with _follow_up_lock:
        _pending_follow_up = FollowUpArm(deadline_ns=deadline_ns, epoch=epoch)
    LOG.info(
        "follow_up.armed window_ms=%d epoch=%d", signal.window_ms, epoch
    )


def take_pending_follow_up() -> "FollowUpArm | None":
    """Atomically pop the pending follow-up arm (one-shot)."""
    global _pending_follow_up
    with _follow_up_lock:
        arm = _pending_follow_up
        _pending_follow_up = None
    return arm


def follow_up_arm_superseded(arm: "FollowUpArm") -> bool:
    """True when a superseding wake advanced the active epoch past the arm's
    originating turn — the arm is stale and must be dropped (the newer turn now
    owns the listen window + duck, so driving the window or firing its timeout
    cancel would target the wrong turn). `epoch == 0` is unstamped/back-compat
    and not checkable, so it is never treated as superseded."""
    return arm.epoch > 0 and get_active_epoch() > arm.epoch


def set_current_listen_token(token: object | None) -> None:
    """Mirror the latest listen window's token (from `/listening/start`) so a
    follow-up window opened off the back of this turn can cancel it on a
    silent timeout. One conversation at a time, so a single slot suffices."""
    global _current_listen_token
    with _follow_up_lock:
        _current_listen_token = token


def get_current_listen_token() -> object | None:
    with _follow_up_lock:
        return _current_listen_token


def _stale_epoch_drop(request_epoch: int, active_epoch: int) -> bool:
    """True when a /play-canned request is for a SUPERSEDED turn and must
    be dropped. request_epoch 0 = unstamped (CLI/old-orchestrator) and is
    never dropped; a request strictly OLDER than the active epoch is."""
    return request_epoch > 0 and request_epoch < active_epoch


# True while sounddevice is mid-playback. stop_chime() calls sd.stop()
# to interrupt; the watchdog Timer also flips it on auto-silence.
_chime_sd_active: bool = False
# Set to True by stop_chime() when sounddevice was the active backend,
# so play_chime_blocking can mark `interrupted=True` in its return.
_chime_sd_interrupted: bool = False
# unified-barge-in: hold the active chime's full-volume PCM + samplerate
# so /chime/duck and /chime/restore can stop the in-flight playback and
# replay a scaled (or un-scaled) version on the same sink. None when no
# chime is active.
_chime_sd_arr: np.ndarray | None = None
_chime_sd_rate: int | None = None
# Current attenuation in dB applied to the chime sink (0 = full volume).
_chime_sd_attenuation_db: float = 0.0


def _device_default_samplerate() -> int | None:
    """Best-effort lookup of PortAudio's default output device samplerate.
    Returns None if the device can't be queried (no default device, no
    PortAudio backend, etc.) — callers should then attempt the WAV's
    native rate and accept any "Invalid sample rate" failure."""
    try:
        idx = sd.default.device[1]
        if idx is None or idx == -1:
            return None
        info = sd.query_devices(idx)
        rate = info.get("default_samplerate")
        if rate is None:
            return None
        return int(rate)
    except Exception:
        return None


def _resample_to_int16(arr: np.ndarray, src_rate: int, target_rate: int) -> np.ndarray:
    """Linear-interpolation resample of int16 PCM samples. Used to bridge
    the gap between WAV-file native rates (typically 16 kHz / 22 kHz from
    the Piper voice) and the C50 USB DAC's PortAudio-default 48 kHz —
    PortAudio's `OutputStream` does not auto-resample and refuses to open
    when the requested rate isn't supported (`PaErrorCode -9997`).

    Linear interpolation is adequate for chime/TTS use cases. Audio
    quality is dominated by the source sample rate, not the resampler.
    """
    if src_rate == target_rate:
        return arr
    ratio = target_rate / src_rate
    new_len = max(1, int(round(len(arr) * ratio)))
    src_indices = np.arange(len(arr), dtype=np.float64)
    new_indices = np.linspace(0, len(arr) - 1, new_len, dtype=np.float64)
    resampled = np.interp(new_indices, src_indices, arr.astype(np.float32))
    return np.clip(resampled, -32768, 32767).astype(np.int16)


def _resolve_chime_path(wav_file: str) -> Path | None:
    """Resolve a chime WAV filename to a path inside CHIME_DIR.

    Filenames are restricted to a leaf name to defend against path traversal.
    Returns None if the resolved path doesn't exist.
    """
    if not wav_file or "/" in wav_file or wav_file.startswith("."):
        return None
    candidate = CHIME_DIR / wav_file
    if not candidate.exists():
        return None
    return candidate


def _play_chime_via_sounddevice(path: Path) -> dict | None:
    """Play `path` via PortAudio. Returns a diagnostic dict on success
    (or interruption/auto-silence), or None if PortAudio failed and the
    caller should fall back to aplay.
    """
    global _chime_sd_active, _chime_sd_interrupted
    started = time.monotonic()
    try:
        with wave.open(str(path), "rb") as wf:
            frames = wf.readframes(wf.getnframes())
            arr = np.frombuffer(frames, dtype=np.int16)
            wav_rate = wf.getframerate()
            wav_channels = wf.getnchannels()
            wav_width = wf.getsampwidth()
    except Exception as err:
        LOG.warning("chime: failed to read WAV %s: %s", path, err)
        return None

    # wake-speaker-warmup: prepend the low-frequency lead-in so the amp gate is
    # open before the first beep (the chime is a non-wake path). One continuous
    # buffer — resampling below covers both the lead-in and the chime. The
    # lead-in generator is int16 mono, so guard on format (matching
    # `_write_chime_with_lead_in`) to avoid corrupting an exotic chime WAV.
    if WARMUP_ENABLED and wav_channels == 1 and wav_width == 2:
        arr = np.concatenate([_warmup_lead_in_pcm(wav_rate), arr])

    # Resample to the device's native rate if known. The C50 USB DAC's
    # PortAudio default is 48 kHz; chime WAVs are typically 16 kHz.
    # PortAudio's `OutputStream` refuses to open at unsupported rates
    # ("Invalid sample rate" PaErrorCode -9997), so we MUST match the
    # device rate or accept that path's failure (caller falls back to
    # aplay).
    device_rate = _device_default_samplerate()
    play_rate = wav_rate
    play_arr = arr
    if device_rate and device_rate != wav_rate:
        play_arr = _resample_to_int16(arr, wav_rate, device_rate)
        play_rate = device_rate

    with _chime_lock:
        _chime_sd_active = True
        _chime_sd_interrupted = False
        # Stash the active chime's PCM so /chime/duck can re-play it scaled.
        global _chime_sd_arr, _chime_sd_rate, _chime_sd_attenuation_db
        _chime_sd_arr = play_arr
        _chime_sd_rate = play_rate
        _chime_sd_attenuation_db = 0.0

    timed_out = False
    auto_silence = threading.Timer(float(CHIME_AUTO_SILENCE_S), sd.stop)
    auto_silence.daemon = True

    try:
        # Play the WAV once. The WAV itself is long enough (~20s of the
        # 3-beep pattern repeated) to satisfy the kitchen-timer UX
        # without us blocking the satellite's HTTP server for an
        # unbounded duration. sd.stop() (called by the auto-silence
        # watchdog or stop_chime() via /chime/stop) ends playback early.
        # An earlier loop=True attempt held the request handler for up
        # to 60s and triggered PortAudio state corruption after the
        # satellite restart (UTM-specific quirk).
        sd.play(play_arr, samplerate=play_rate)
        auto_silence.start()
        sd.wait()
    except Exception as err:
        LOG.warning("chime playback via sounddevice failed: %s", err)
        with _chime_lock:
            _chime_sd_active = False
        auto_silence.cancel()
        return None
    finally:
        # If the watchdog already fired, this is a no-op; if not, cancel it.
        # `Timer.finished` is set after the callback runs.
        if auto_silence.finished.is_set():
            timed_out = True
        else:
            auto_silence.cancel()
        with _chime_lock:
            _chime_sd_active = False
            _chime_sd_arr = None
            _chime_sd_rate = None
            _chime_sd_attenuation_db = 0.0

    played_ms = int((time.monotonic() - started) * 1000)
    interrupted = _chime_sd_interrupted and not timed_out
    return {
        "completed": (not interrupted) and (not timed_out),
        "interrupted": interrupted,
        "auto_silenced": timed_out,
        "played_ms": played_ms,
    }


def _write_chime_with_lead_in(path: Path) -> Path | None:
    """wake-speaker-warmup: write a temp WAV that is the warm-up lead-in
    followed by the chime `path`, as one continuous stream (same format).
    Returns the temp path, or None on any failure so the caller falls back to
    the un-prefixed chime — a possibly-late gate beats a dropped chime."""
    try:
        with wave.open(str(path), "rb") as wf:
            n_ch = wf.getnchannels()
            rate = wf.getframerate()
            width = wf.getsampwidth()
            frames = wf.readframes(wf.getnframes())
        if width != 2 or n_ch != 1:
            # The lead-in generator is int16 mono; skip on exotic formats.
            return None
        lead = _warmup_lead_in_pcm(rate).tobytes()
        fd, tmp = tempfile.mkstemp(prefix="radiobox-chime-lead-", suffix=".wav")
        os.close(fd)
        with wave.open(tmp, "wb") as out:
            out.setnchannels(1)
            out.setsampwidth(2)
            out.setframerate(rate)
            out.writeframes(lead + frames)
        return Path(tmp)
    except Exception as err:
        LOG.warning("chime lead-in build failed (%s); playing without it", err)
        return None


def _play_chime_via_aplay(path: Path) -> dict:
    """Fallback path: shell out to aplay. Used only when sounddevice
    failed (e.g. no PortAudio backend reachable). Goes through the ALSA
    `CHIME_DEVICE` alias which on Pi is `plug_XVF3800`; on hosts where
    dmix works, this is the canonical path."""
    play_path = path
    lead_tmp: Path | None = None
    if WARMUP_ENABLED:
        lead_tmp = _write_chime_with_lead_in(path)
        if lead_tmp is not None:
            play_path = lead_tmp
    command = ["aplay", "-q"]
    if CHIME_DEVICE:
        command.extend(["-D", CHIME_DEVICE])
    command.append(str(play_path))

    started = time.monotonic()
    try:
        proc = subprocess.Popen(
            command,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )
    except FileNotFoundError as err:
        LOG.warning("chime aplay launch failed: %s", err)
        if lead_tmp is not None:
            lead_tmp.unlink(missing_ok=True)
        return {"completed": False, "interrupted": False, "played_ms": 0,
                "error": "aplay_unavailable"}

    with _chime_lock:
        global _chime_process
        if _chime_process is not None and _chime_process.poll() is None:
            _chime_process.kill()
        _chime_process = proc

    interrupted = False
    timed_out = False
    try:
        proc.wait(timeout=CHIME_AUTO_SILENCE_S)
    except subprocess.TimeoutExpired:
        LOG.warning("chime auto-silence after %ds; killing playback", CHIME_AUTO_SILENCE_S)
        proc.kill()
        proc.wait()
        timed_out = True
    finally:
        with _chime_lock:
            if _chime_process is proc:
                _chime_process = None
        if lead_tmp is not None:
            lead_tmp.unlink(missing_ok=True)

    played_ms = int((time.monotonic() - started) * 1000)
    rc = proc.returncode
    if rc is not None and rc < 0:
        interrupted = True

    return {
        "completed": (not interrupted) and (not timed_out),
        "interrupted": interrupted,
        "auto_silenced": timed_out,
        "played_ms": played_ms,
    }


def _play_chime_via_pwplay(path: Path) -> dict:
    """§3.3 PipeWire chime path: play via pw-play as a graph client, tagged
    media.role=Notification (WirePlumber pins it to kitchen). Managed as a
    subprocess via `_chime_process` — the SAME slot the aplay backend uses — so
    stop_chime()/auto-silence kill it and attenuate_chime() silences it. Like
    the aplay backend, pw-play has no live volume control, so a barge-in duck
    degrades to silencing the remainder of the chime (acceptable: the user is
    mid-command)."""
    # wake-speaker-warmup: prepend the lead-in so the amp gate opens before the
    # first beep (this is the production chime path under PipeWire).
    play_path = path
    lead_tmp: Path | None = None
    if WARMUP_ENABLED:
        lead_tmp = _write_chime_with_lead_in(path)
        if lead_tmp is not None:
            play_path = lead_tmp
    command = _pwplay_command(play_path)
    started = time.monotonic()
    try:
        proc = subprocess.Popen(
            command,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )
    except FileNotFoundError as err:
        LOG.warning("chime pw-play launch failed: %s", err)
        if lead_tmp is not None:
            lead_tmp.unlink(missing_ok=True)
        return {"completed": False, "interrupted": False, "played_ms": 0,
                "error": "pwplay_unavailable"}

    with _chime_lock:
        global _chime_process
        if _chime_process is not None and _chime_process.poll() is None:
            _chime_process.kill()
        _chime_process = proc

    interrupted = False
    timed_out = False
    try:
        proc.wait(timeout=CHIME_AUTO_SILENCE_S)
    except subprocess.TimeoutExpired:
        LOG.warning("chime auto-silence after %ds; killing playback", CHIME_AUTO_SILENCE_S)
        proc.kill()
        proc.wait()
        timed_out = True
    finally:
        with _chime_lock:
            if _chime_process is proc:
                _chime_process = None
        if lead_tmp is not None:
            lead_tmp.unlink(missing_ok=True)

    played_ms = int((time.monotonic() - started) * 1000)
    rc = proc.returncode
    if rc is not None and rc < 0:
        interrupted = True

    return {
        "completed": (not interrupted) and (not timed_out),
        "interrupted": interrupted,
        "auto_silenced": timed_out,
        "played_ms": played_ms,
    }


def play_chime_blocking(wav_file: str) -> dict:
    """Play `wav_file` from CHIME_DIR.

    Blocks until the WAV ends, the auto-silence timeout (60s) elapses, or
    a parallel call to :func:`stop_chime` interrupts playback. Returns a
    diagnostic dict mirroring the orchestrator's ``ChimeStartResponse``
    contract (see ``crates/radiobox-orchestrator/src/satellite_client.rs``).

    Tries PortAudio (via sounddevice) first to match the canned-ack
    working path; falls back to ``aplay -D $CHIME_DEVICE`` if PortAudio
    fails to open or play. The PortAudio path bypasses the ALSA dmix
    layer, so concurrent radio (mpv via dmix) on the same hardware
    output may compete on USB-exclusive devices — acceptable trade-off
    while the dmix issue is investigated separately.
    """
    path = _resolve_chime_path(wav_file)
    if path is None:
        LOG.warning("chime wav %r not found in %s", wav_file, CHIME_DIR)
        return {"completed": False, "interrupted": False, "played_ms": 0,
                "error": "chime_wav_not_found"}

    # §3.3 PipeWire cutover: under the engine, pw-play is the only backend (the
    # card is owned by PipeWire; sounddevice/aplay can't open it).
    if PIPEWIRE_MODE:
        return _play_chime_via_pwplay(path)

    sd_result = _play_chime_via_sounddevice(path)
    if sd_result is not None:
        return sd_result
    return _play_chime_via_aplay(path)


def _scale_int16(arr: np.ndarray, delta_db: float) -> np.ndarray:
    """Return arr scaled by 10**(-delta_db/20). Clipped to int16 range."""
    if delta_db <= 0.0:
        return arr
    factor = 10.0 ** (-delta_db / 20.0)
    scaled = arr.astype(np.float32) * factor
    return np.clip(scaled, -32768, 32767).astype(np.int16)


def attenuate_chime(delta_db: float) -> bool:
    """Attenuate the in-flight chime by `delta_db` dB (unified-barge-in).

    Backend-aware:
    - sounddevice backend: stop current playback, replay same PCM scaled
      down by `delta_db`. Best-effort attenuation (a brief restart blip
      is audible but acceptable while the user is mid-wake).
    - aplay backend: aplay has no live volume control, so "attenuate"
      degrades to silencing the chime entirely for the remainder of the
      WAV. This is the right behaviour on UTM where mic+speaker share a
      device — the chime would drown the captured command otherwise.

    Returns True if a chime was active and attenuated (or silenced as
    the aplay-fallback equivalent), False if no chime is playing.

    Hardware-AEC routing on the XVF3800 (Slice 9) will eventually let
    the chime keep playing at a real attenuation level via the
    sounddevice path.
    """
    global _chime_sd_attenuation_db
    with _chime_lock:
        sd_active = (
            _chime_sd_active
            and _chime_sd_arr is not None
            and _chime_sd_rate is not None
        )
        aplay_active = _chime_process is not None and _chime_process.poll() is None
        if not sd_active and not aplay_active:
            return False
        if sd_active:
            arr = _chime_sd_arr
            rate = _chime_sd_rate
            _chime_sd_attenuation_db = float(delta_db)
    if sd_active:
        sd.stop()
        scaled = _scale_int16(arr, float(delta_db))
        try:
            sd.play(scaled, samplerate=rate)
            return True
        except Exception as err:
            LOG.warning("chime attenuate sounddevice replay failed: %s", err)
            # Fall through to stop_chime() as a degraded duck.
    # aplay backend (or sd replay failure): silence the chime for the
    # rest of its run. The orchestrator's restore_after_listen will be a
    # no-op for this case (chime is no longer active).
    LOG.info("chime attenuate via stop (aplay backend has no live volume)")
    stop_chime()
    return True


def restore_chime() -> bool:
    """Restore the in-flight chime to full volume (unified-barge-in).

    Sounddevice backend: stops the attenuated playback and replays the
    original PCM at full volume.

    Aplay / pw-play (PIPEWIRE_MODE) backend: always a no-op returning False.
    The subprocess was killed by `attenuate_chime` and neither aplay nor
    pw-play can seek, so "restoring" would mean restarting from the beginning
    — a worse UX than letting the chime end early. (The orchestrator's
    restore-after-listen will see False here even though the duck succeeded;
    that's an expected telemetry no-op, not a failure.)

    Returns True if a chime was restored to full volume, False otherwise.
    """
    global _chime_sd_attenuation_db
    with _chime_lock:
        if not _chime_sd_active or _chime_sd_arr is None or _chime_sd_rate is None:
            return False
        if _chime_sd_attenuation_db <= 0.0:
            return False
        arr = _chime_sd_arr
        rate = _chime_sd_rate
        _chime_sd_attenuation_db = 0.0
    sd.stop()
    try:
        sd.play(arr, samplerate=rate)
    except Exception as err:
        LOG.warning("chime restore replay failed: %s", err)
        return False
    return True


def stop_chime() -> bool:
    """Interrupt any in-flight chime playback (either backend). Returns
    True if a chime was actually running and got stopped; False if no
    chime was active."""
    global _chime_sd_interrupted
    with _chime_lock:
        sd_active = _chime_sd_active
        proc = _chime_process

    if sd_active:
        with _chime_lock:
            _chime_sd_interrupted = True
        sd.stop()
        return True

    if proc is not None and proc.poll() is None:
        proc.kill()
        return True
    return False


class PrerollBuffer:
    """Rolling ring buffer of recent mic frames stamped with monotonic_ns.

    Holds at least ``preroll_ms`` worth of audio plus a small safety margin
    so a slice from ``T - preroll_ms`` can be served without truncation.
    Unified-barge-in uses this to prepend the wake phrase to the captured
    WAV — the orchestrator strips the phrase post-ASR before invoking the LLM.
    """

    def __init__(self, preroll_ms: int, sample_rate: int = SAMPLE_RATE):
        self._preroll_ms = preroll_ms
        self._sample_rate = sample_rate
        frame_ms = max(1, (FRAME_SAMPLES * 1000) // sample_rate)
        # +4 frames of safety margin to absorb scheduling jitter between
        # append() and slice_from() so the oldest in-range chunk is still
        # present at slice time.
        capacity = max(1, (preroll_ms // frame_ms) + 4)
        self._chunks: deque[tuple[int, np.ndarray]] = deque(maxlen=capacity)

    def append(self, frame: np.ndarray, timestamp_ns: int) -> None:
        self._chunks.append((timestamp_ns, frame))

    def slice_from(self, timestamp_ns: int) -> np.ndarray:
        """Return concatenated int16 samples for all chunks whose timestamp
        is >= ``timestamp_ns``. Empty if the buffer holds nothing in range.
        Logs ``wake.preroll_partial`` at DEBUG when the buffer's oldest
        chunk is later than the requested timestamp (cold-start case).
        """
        chunks = list(self._chunks)
        if not chunks:
            LOG.debug("wake.preroll_partial empty_buffer requested=%d", timestamp_ns)
            return np.empty(0, dtype=np.int16)
        oldest_ts = chunks[0][0]
        if oldest_ts > timestamp_ns:
            LOG.debug(
                "wake.preroll_partial requested=%d oldest=%d gap_ms=%d",
                timestamp_ns,
                oldest_ts,
                (oldest_ts - timestamp_ns) // 1_000_000,
            )
        selected = [arr for ts, arr in chunks if ts >= timestamp_ns]
        if not selected:
            return np.empty(0, dtype=np.int16)
        return np.concatenate(selected)


def preroll_tail_has_speech(
    preroll_slice: np.ndarray,
    *,
    threshold: float,
    boundary_ms: int,
    probe_vad: SileroVoiceActivityDetector | None = None,
) -> bool:
    """True iff the last ``boundary_ms`` of ``preroll_slice`` is continuously
    at/above ``threshold`` on a fresh VAD pass — i.e. speech was still
    ongoing at the exact moment the wake→capture handoff happened.

    Used to relax window 1's ``min_speech_ms`` gate (see
    ``DEFAULT_VAD_PREROLL_BOUNDARY_MS``) for the short-command-endpointing
    fix: a command spoken promptly after the wake word can have its onset
    (and most of its energy) inside the preroll span, decaying across the
    boundary rather than starting fresh in the live capture window.

    Runs on a SEPARATE VAD instance from window 1's live capture VAD — this
    check happens BEFORE that VAD is touched, so it must not perturb its
    recurrent state. ``probe_vad``, when supplied, is that separate instance:
    reset (cheap — no new ONNX session) at the start of every call and
    reused across wake events, so this check does not construct a fresh
    ``SileroVoiceActivityDetector`` (a new ONNX session) on every single
    wake. When omitted (e.g. ad-hoc/test callers), a throwaway instance is
    constructed and warmed here, matching the cost this parameter exists to
    avoid in the hot path. Silero is a stateful (recurrent) model: probing
    only the tail chunks cold (no preceding context) yields materially
    lower, unreliable probabilities than the same audio would score
    mid-stream, so the WHOLE preroll slice is fed through in order and only
    the outputs for chunks inside the trailing ``boundary_ms`` window are
    checked against ``threshold`` — this reproduces the probabilities the
    live capture VAD would have produced had it been running continuously
    across the boundary instead of resetting at capture-open. ``boundary_ms
    <= 0`` or an empty/short preroll slice returns False (no evidence,
    falls back to the normal gate).
    """
    if boundary_ms <= 0 or preroll_slice is None or preroll_slice.size == 0:
        return False
    n = VAD_CHUNK_SAMPLES
    boundary_samples = int(boundary_ms * SAMPLE_RATE / 1000)
    if boundary_samples < n:
        return False
    if probe_vad is not None:
        vad = probe_vad
        vad.reset()
    else:
        vad = SileroVoiceActivityDetector()
        # Same warm+reset convention as run_loop's main `vad` instance (see
        # its construction below): settles the ONNX session's initial state
        # before any real audio hits it, matching how the live capture VAD
        # is always primed before use.
        vad.process_array(np.zeros(VAD_CHUNK_SAMPLES, dtype=np.float32))
        vad.reset()
    boundary_start = preroll_slice.size - boundary_samples
    saw_chunk = False
    ok = True
    for off in range(0, preroll_slice.size - n + 1, n):
        sub = preroll_slice[off : off + n].astype(np.float32) / 32768.0
        try:
            prob = float(vad.process_array(sub))
        except Exception as err:  # pragma: no cover - defensive
            LOG.warning("preroll-tail VAD probe failed: %s", err)
            return False
        if off >= boundary_start:
            saw_chunk = True
            if prob < threshold:
                ok = False
    return ok and saw_chunk


def prime_vad_with_preroll(vad: SileroVoiceActivityDetector, preroll_slice: np.ndarray) -> None:
    """Feed ``preroll_slice`` through ``vad`` (mutating its recurrent state)
    before window 1's live capture opens.

    Root-cause half of voice-reliability/02-vad-short-command-endpointing:
    the live capture VAD is reset (cold) at window-1 start, discarding all
    acoustic momentum from any speech already in progress. Silero is a
    stateful model — probed cold, an utterance that's mid-word when capture
    opens scores substantially lower for its first several chunks than it
    would mid-stream (measured on the 2026-07-24 corpus: turn 0b112f9a's
    first three post-wake chunks score 0.94/0.83/0.56 primed vs. 0.08/0.07/
    0.02 cold on the SAME audio). Priming with the real preroll audio right
    before the live loop starts — instead of resetting — makes the VAD's
    view of a boundary-straddling utterance match what it would have scored
    had it been running continuously. Does not touch ``vad_endpointed_capture``'s
    own per-call bookkeeping (speech_chunks/consecutive_speech/chunks_seen
    all still start at 0) — only the underlying model's hidden state.
    Failures are logged and swallowed (falls back to today's cold-start
    behaviour) rather than blocking capture.
    """
    if preroll_slice is None or preroll_slice.size == 0:
        return
    n = VAD_CHUNK_SAMPLES
    for off in range(0, preroll_slice.size - n + 1, n):
        sub = preroll_slice[off : off + n].astype(np.float32) / 32768.0
        try:
            vad.process_array(sub)
        except Exception as err:  # pragma: no cover - defensive
            LOG.warning("preroll VAD priming failed; window 1 opens cold: %s", err)
            return


def vad_endpointed_capture(
    frames_iter: Iterator[np.ndarray],
    vad: SileroVoiceActivityDetector,
    *,
    max_frames: int,
    tail_ms: int,
    no_speech_ms: int,
    threshold: float,
    min_speech_ms: int = 0,
) -> tuple[list[np.ndarray], bool, int, bool, int | None]:
    """Capture frames from `frames_iter` until VAD endpoints, hard cap is hit, or no speech is detected.

    Returns ``(captured_frames, speech_seen, speech_ms, no_speech_bailed,
    first_speech_ns)``. Caller dispatches when ``speech_seen`` is true;
    otherwise logs a diagnostic and returns to the listening loop.

    ``first_speech_ns`` is the ``time.monotonic_ns()`` stamp of the first VAD
    sub-chunk whose probability crossed ``threshold`` in this live capture, or
    ``None`` if no chunk ever crossed it (no command spoken). The caller pairs
    it with the wake-detect stamp to compute ``wake_to_command_gap_ms``; the
    ``None`` case is what makes "no command" distinguishable from "command at
    t=0" (the attribute is then omitted rather than emitted as 0).

    ``min_speech_ms`` requires that many milliseconds of *consecutive* speech
    chunks before the silence-tail endpoint will fire. Brief blips (mic clicks,
    music fade-out leaking during the audio duck, breath noise) reset the
    consecutive counter and don't qualify as a real utterance — so the loop
    keeps listening through a natural pause between "Hey Jarvis" and the
    command. ``min_speech_ms=0`` restores the old "any chunk counts" behaviour.
    """
    sub_chunk = VAD_CHUNK_SAMPLES
    tail_chunks = max(1, (tail_ms + VAD_CHUNK_MS - 1) // VAD_CHUNK_MS)
    no_speech_chunks = max(1, (no_speech_ms + VAD_CHUNK_MS - 1) // VAD_CHUNK_MS)
    min_speech_chunks = (
        max(1, (min_speech_ms + VAD_CHUNK_MS - 1) // VAD_CHUNK_MS)
        if min_speech_ms > 0
        else 0
    )

    captured: list[np.ndarray] = []
    pending = np.empty(0, dtype=np.int16)
    silence_run = 0
    speech_seen = False
    speech_chunks = 0
    consecutive_speech = 0
    chunks_seen = 0
    first_speech_ns: int | None = None

    for _ in range(max_frames):
        try:
            frame = next(frames_iter)
        except StopIteration:
            break
        captured.append(frame.copy())
        pending = np.concatenate([pending, frame]) if pending.size else frame.copy()

        while pending.size >= sub_chunk:
            sub = pending[:sub_chunk].astype(np.float32) / 32768.0
            pending = pending[sub_chunk:]
            chunks_seen += 1
            try:
                prob = float(vad.process_array(sub))
            except Exception as err:  # pragma: no cover - defensive
                LOG.warning("VAD process failed; falling back to hard-cap: %s", err)
                return (
                    captured,
                    speech_seen,
                    speech_chunks * VAD_CHUNK_MS,
                    False,
                    first_speech_ns,
                )

            if prob >= threshold:
                # Stamp the first threshold crossing. This is the VAD-*response*
                # onset (wall-clock when process_array returned a positive for
                # this sub-chunk), so it includes one VAD-chunk processing
                # latency (~1 ms on Pi) over the true acoustic onset — fine for
                # the wake-to-command gap, which is a coarse tuning signal.
                if first_speech_ns is None:
                    first_speech_ns = time.monotonic_ns()
                speech_chunks += 1
                consecutive_speech += 1
                silence_run = 0
                # speech_seen latches once the consecutive run crosses the gate.
                if consecutive_speech >= min_speech_chunks:
                    speech_seen = True
            else:
                consecutive_speech = 0
                if speech_seen:
                    silence_run += 1
                    if silence_run >= tail_chunks:
                        return (
                            captured,
                            True,
                            speech_chunks * VAD_CHUNK_MS,
                            False,
                            first_speech_ns,
                        )
                else:
                    if chunks_seen >= no_speech_chunks:
                        return captured, False, 0, True, first_speech_ns

    # End-of-stream or hard cap.
    return (
        captured,
        speech_seen,
        speech_chunks * VAD_CHUNK_MS,
        False,
        first_speech_ns,
    )


def _dispatch_and_arm(
    cfg: Config,
    wav_bytes: bytes,
    *,
    confidence: float,
    turn_id: str,
    epoch: int,
) -> None:
    """Daemon-thread target: dispatch, then arm a follow-up window from the
    response. The arm is read back on the loop thread next iteration."""
    signal = dispatch(
        cfg, wav_bytes, confidence=confidence, turn_id=turn_id, epoch=epoch
    )
    arm_follow_up(signal, epoch=epoch)


def dispatch_async(
    cfg: Config,
    wav_bytes: bytes,
    *,
    confidence: float,
    turn_id: str = "",
    epoch: int = 0,
) -> None:
    # Run dispatch off-thread so the capture loop is never blocked while the
    # orchestrator runs the voice pipeline (which can take several seconds).
    # The epoch is captured here as a bound kwarg (per-turn), NOT read from
    # the global inside the thread — by the time the thread runs, the loop
    # may have advanced the global to a newer turn. The thread also arms any
    # follow-up window from the response (read back on the loop thread).
    threading.Thread(
        target=_dispatch_and_arm,
        args=(cfg, wav_bytes),
        kwargs={"confidence": confidence, "turn_id": turn_id, "epoch": epoch},
        daemon=True,
    ).start()


def _execute_dispatch(
    cfg: Config,
    action,
    *,
    turn_id: str,
    best_score: float,
    captured: list[np.ndarray],
    preroll_slice: np.ndarray | None = None,
    epoch: int = 0,
) -> None:
    """Execute a DISPATCH ``TurnAction``: cues, WAV assembly, POST /listen.

    This is the satellite's reusable capture-and-dispatch step. The wake path,
    the after-boop second window, and (in future) an orchestrator-triggered
    follow-up turn all route their captured audio through here so the
    cue/dispatch contract lives in exactly one place. The decision of WHICH
    WAV to build and WHICH cues to fire is carried by ``action`` (from the
    turn policy); this function only enacts it.
    """
    if action.play_tick:
        play_tick(cfg)
    if action.schedule_ack:
        schedule_deferred_ack(cfg.ack_grace_ms, turn_id=turn_id)

    if action.wav_source == WavSource.PREROLL_PLUS_CAPTURE:
        if cfg.input_mode == "fixture":
            assert cfg.fixture_path is not None
            wav_bytes = cfg.fixture_path.read_bytes()
            # Fixture mode dispatches synchronously (no daemon thread), so arm
            # any follow-up window directly from the return rather than via the
            # `_dispatch_and_arm` thread the alsa path uses.
            signal = dispatch(
                cfg, wav_bytes, confidence=best_score, turn_id=turn_id, epoch=epoch
            )
            arm_follow_up(signal, epoch=epoch)
            return
        # Prepend the preroll slice so the wake phrase is in the WAV.
        all_samples = (
            [preroll_slice] + captured
            if preroll_slice is not None and preroll_slice.size
            else captured
        )
        wav_bytes = encode_wav(np.concatenate(all_samples))
    elif action.wav_source == WavSource.CAPTURE_ONLY:
        wav_bytes = encode_wav(np.concatenate(captured))
    else:
        return

    dispatch_async(cfg, wav_bytes, confidence=best_score, turn_id=turn_id, epoch=epoch)


def _run_second_window(
    cfg: Config,
    frames: Iterator[np.ndarray],
    vad,
    *,
    capture_frames: int,
    turn_id: str,
    best_score: float,
    wake_detect_ns: int,
    listen_token: object | None,
    epoch: int = 0,
) -> None:
    """Play the late-boop, open a second VAD window, and act on its outcome.

    Option 2 (unified-barge-in follow-up): the late-boop is a "go ahead, I'm
    still listening" prompt, not a "gave up" cue. After firing the boop we
    re-open capture so the user can speak their command. If the second window
    also no-speeches, we truly give up and release the orchestrator's listen
    window.

    wake-warmup-boop-race: on a COLD turn (the amp gate was closed at wake
    detection, so `start_warmup` is still in flight) the boop would otherwise
    fire while the gate is still opening and be swallowed — the user hears
    nothing and the turn silently abandons. Defer the boop until the warm-up's
    gate-open lead-in has elapsed (`warmup_gate_wait_ns`); on a WARM turn
    (warm-up already finished/stopped/disabled) this is a zero-wait no-op, so
    warm-turn boop timing — and the after-boop no-speech clock, which starts
    right after this call — is unchanged.
    """
    gate_wait_ns = warmup_gate_wait_ns()
    if gate_wait_ns > 0:
        LOG.info("wake.late_boop_gated wait_ms=%d", gate_wait_ns // 1_000_000)
        time.sleep(gate_wait_ns / 1_000_000_000)
    play_late_boop()
    # Small grace for the boop to drain — on hardware with a separate
    # canned-ack sink this is just a courtesy delay; on UTM where mic+speaker
    # share the device, it stops the boop tone polluting the capture's
    # leading edge.
    time.sleep(0.25)
    # Drain any audio captured during the boop so VAD starts fresh.
    vad.reset()
    # Second window is more patient than the first: the user heard a "go
    # ahead" prompt and now needs time to start speaking.
    second_no_speech_ms = max(
        cfg.vad_no_speech_ms, DEFAULT_SECOND_WINDOW_NO_SPEECH_MS
    )
    with trace_span(
        "wake.capture_after_boop",
        {
            "wake_confidence": round(float(best_score), 4),
            "wake_model": cfg.model_name,
            "no_speech_ms": second_no_speech_ms,
        },
    ) as span_attrs:
        (
            captured2,
            speech_seen2,
            speech_ms2,
            no_speech_bailed2,
            first_speech_ns2,
        ) = vad_endpointed_capture(
            frames,
            vad,
            max_frames=capture_frames,
            tail_ms=cfg.vad_tail_ms,
            no_speech_ms=second_no_speech_ms,
            threshold=cfg.vad_threshold,
            min_speech_ms=cfg.vad_min_speech_ms,
        )
        span_attrs["vad_endpointed"] = bool(speech_seen2 and not no_speech_bailed2)
        span_attrs["vad_speech_ms"] = int(speech_ms2)
        span_attrs["vad_no_speech_bailed"] = bool(no_speech_bailed2)
        # Gap measured from the original wake-detect event (the boop + drain
        # delay is legitimately part of the gap here).
        if first_speech_ns2 is not None:
            span_attrs["wake_to_command_gap_ms"] = (
                first_speech_ns2 - wake_detect_ns
            ) // 1_000_000
    vad.reset()

    action2 = decide_after_second_window(
        SecondWindowFacts(
            speech_seen=speech_seen2,
            no_speech_bailed=no_speech_bailed2,
            captured=bool(captured2),
        )
    )
    if action2.kind == ActionKind.DISPATCH:
        LOG.info("wake.boop_then_listen_dispatch speech_ms=%d", speech_ms2)
        # No preroll for the second window — the wake phrase is far in the
        # past and the boop is just-played. No satellite-local cue here: the
        # boop already gave the user the "I'm listening" feedback.
        _execute_dispatch(
            cfg,
            action2,
            turn_id=turn_id,
            best_score=best_score,
            captured=captured2,
            epoch=epoch,
        )
    else:
        # Terminal "we gave up" branch — release the orchestrator's listen
        # window so audio resumes immediately rather than waiting for the
        # watchdog.
        LOG.info(
            "wake.no_speech_after_boop model=%s — returning to listening",
            cfg.model_name,
        )
        # voice-reliability/02-vad-short-command-endpointing: a double bail
        # (no speech in either window) ends with a spoken "I didn't catch
        # that" rather than silence — the user heard a boop promising
        # "I'm listening" and deserves to know the box gave up, not just
        # silent abandonment. Fire-and-forget on the canned-ack sink, same
        # failure tolerance as the boop (missing WAV → WARN, never crash).
        play_didnt_catch_that()
        if action2.cancel_listen:
            post_listening_cancel(cfg, listen_token)


def _run_follow_up_window(
    cfg: Config,
    frames: Iterator[np.ndarray],
    vad,
    *,
    capture_frames: int,
    arm: "FollowUpArm",
    listen_token: object | None,
) -> None:
    """Drive a no-wake follow-up capture window until the deadline or a
    resolving reply.

    OpenWakeWord is NOT run: the orchestrator already holds the listen window
    and the duck open across the clarifying prompt, so we re-arm a
    VAD-endpointed capture directly. The window spans MULTIPLE captures — a
    class-4 discard (cross-talk / unparseable) keeps it open (the response
    carries `expecting_followup` again) and we re-arm within the SAME deadline,
    so a real answer spoken after some kitchen noise still lands. A resolving
    reply (dismissal / command / in-context answer) comes back with
    `expecting_followup` cleared and closes the window. On the deadline with no
    resolving reply, the satellite signals expiry via `/listening/cancel` so the
    orchestrator restores the duck promptly (its watchdog is the backstop).

    A re-wake ("hey jarvis …") spoken into the window is captured as ordinary
    audio and dispatched `source=follow_up`; the orchestrator strips the wake
    phrase and routes the remainder (OWW is deliberately not run concurrently in
    the first cut). One hop: a `source=follow_up` dispatch never itself arms a
    further window — enforced here (we never call `arm_follow_up`) and
    orchestrator-side (the `rounds_used` cap).
    """
    LOG.info("follow_up.window_open epoch=%d", arm.epoch)
    resolved = False
    while time.monotonic_ns() < arm.deadline_ns:
        vad.reset()
        remaining_ms = (arm.deadline_ns - time.monotonic_ns()) // 1_000_000
        if remaining_ms <= 0:
            break
        # Patient like the after-boop second window (the user is mid-reply),
        # but never wait past the window deadline.
        no_speech_ms = min(
            remaining_ms,
            max(cfg.vad_no_speech_ms, DEFAULT_SECOND_WINDOW_NO_SPEECH_MS),
        )
        with trace_span(
            "follow_up.capture",
            {"no_speech_ms": no_speech_ms, "epoch": arm.epoch},
        ) as span_attrs:
            captured, speech_seen, speech_ms, no_speech_bailed, _ = (
                vad_endpointed_capture(
                    frames,
                    vad,
                    max_frames=capture_frames,
                    tail_ms=cfg.vad_tail_ms,
                    no_speech_ms=no_speech_ms,
                    threshold=cfg.vad_threshold,
                    min_speech_ms=cfg.vad_min_speech_ms,
                )
            )
            span_attrs["vad_endpointed"] = bool(speech_seen and not no_speech_bailed)
            span_attrs["vad_speech_ms"] = int(speech_ms)
        # Liveness heartbeat: the window can span many seconds across discards
        # (each capture waits up to the second-window patience), so stamp here —
        # the main detect loop's per-frame tick doesn't run while we're in the
        # window, and a stale clock would false-trip /health into a restart.
        note_audio_loop_tick()
        if not captured:
            # The input stream is exhausted (fixture EOF) — no more audio will
            # arrive, so stop spinning the loop and fall to the timeout path
            # rather than busy-waiting until the deadline.
            break
        if not (speech_seen and not no_speech_bailed):
            # No speech this sub-capture — keep listening until the deadline.
            continue
        # Dispatch the reply SYNCHRONOUSLY: its response decides whether the
        # window stays open (discard) or closes (resolved). No satellite-local
        # cue — the orchestrator's prompt/confirmation is the feedback, exactly
        # like the after-boop second window. The ORIGINATING epoch rides the
        # request so the orchestrator matches it to this open window.
        fu_turn_id = new_turn_id()
        set_turn_id(fu_turn_id)
        # wake-speaker-warmup: a follow-up answer is a fresh spoken turn with
        # no preceding wake in THIS loop iteration — the gate may have re-armed
        # while the user heard the clarifying prompt and formed their reply.
        # Warm it now, before the (synchronous) dispatch, so it is open by the
        # time the reply plays. The same result-dispatch teardown applies.
        start_warmup(cfg)
        wav_bytes = encode_wav(np.concatenate(captured))
        LOG.info("follow_up.dispatch epoch=%d speech_ms=%d", arm.epoch, speech_ms)
        signal = dispatch(
            cfg,
            wav_bytes,
            confidence=0.0,
            turn_id=fu_turn_id,
            epoch=arm.epoch,
            source="follow_up",
        )
        if signal is None or not signal.expecting_followup:
            LOG.info("follow_up.resolved epoch=%d — window closed", arm.epoch)
            resolved = True
            break
        # Class-4 discard: window stays open, re-arm within the SAME deadline
        # (cross-talk must not extend the window).
        LOG.info("follow_up.discard epoch=%d — re-arming", arm.epoch)
    if not resolved:
        LOG.info(
            "follow_up.timeout epoch=%d — returning to wake-listening", arm.epoch
        )
        # Signal deadline-expiry so the orchestrator restores the duck now
        # rather than waiting for its listen-watchdog. Fixture mode never
        # opened a listen window, so there is nothing to cancel.
        if cfg.input_mode == "alsa":
            post_listening_cancel(cfg, listen_token)


def run_loop(cfg: Config) -> None:
    LOG.info(
        "starting detector model=%s confidence=%.2f capture_ms=%d "
        "vad_tail_ms=%d vad_no_speech_ms=%d input=%s",
        cfg.model_name,
        cfg.confidence,
        cfg.capture_ms,
        cfg.vad_tail_ms,
        cfg.vad_no_speech_ms,
        cfg.input_mode,
    )
    # detector-config-hardening: only pass the extra constructor kwargs when
    # the corresponding knob is set, so the default call stays byte-identical
    # to today's bare `Model(wakeword_models=[cfg.model_name])`.
    _model_kwargs: dict = {"wakeword_models": [cfg.model_name]}
    if cfg.wake_detector_vad_threshold > 0:
        _model_kwargs["vad_threshold"] = cfg.wake_detector_vad_threshold
    if cfg.wake_speex_ns:
        _model_kwargs["enable_speex_noise_suppression"] = True
    try:
        model = Model(**_model_kwargs)
    except Exception as err:
        # Enable-before-image-rebuild guard: RADIOBOX_WAKE_SPEEX_NS can be
        # flipped on per-host before the satellite image actually ships
        # speexdsp-ns (see pyproject.toml's Linux-only marker). Rather than
        # crash-loop the container, fall back to construction without the
        # speex kwarg and keep detecting wakes.
        if "enable_speex_noise_suppression" in _model_kwargs:
            LOG.warning(
                "speex noise suppression unavailable — image missing "
                "speexdsp-ns; continuing without it (err=%s)",
                err,
            )
            del _model_kwargs["enable_speex_noise_suppression"]
            model = Model(**_model_kwargs)
        else:
            raise
    # wake-clip-corpus: spool every wake's audio locally and ship it to the
    # NAS receiver, building the labelled corpus for wake-model evaluation.
    # None when RADIOBOX_WAKE_CLIPS_DIR is unset (dev VMs, no NAS).
    clip_spool = wake_clips.from_env()
    vad = SileroVoiceActivityDetector()
    # Warm the ONNX session so the first wake event isn't penalised by cold load.
    vad.process_array(np.zeros(VAD_CHUNK_SAMPLES, dtype=np.float32))
    vad.reset()
    # voice-reliability/02-vad-short-command-endpointing: a SEPARATE,
    # reused probe instance for `preroll_tail_has_speech` — constructing a
    # fresh SileroVoiceActivityDetector (a new ONNX session) on every wake
    # event just to run the boundary check would add avoidable per-wake
    # inference-session overhead; `.reset()` between calls is cheap.
    boundary_probe_vad = SileroVoiceActivityDetector()
    boundary_probe_vad.process_array(np.zeros(VAD_CHUNK_SAMPLES, dtype=np.float32))
    boundary_probe_vad.reset()

    if cfg.input_mode == "alsa":
        frames = alsa_frames(cfg.capture_device, hardware_aec=cfg.hardware_aec)
    else:
        assert cfg.fixture_path is not None
        frames = fixture_frames(cfg.fixture_path)

    capture_frames = max(1, (cfg.capture_ms * SAMPLE_RATE) // (FRAME_SAMPLES * 1000))
    preroll = PrerollBuffer(cfg.preroll_ms)
    # Frame counter for the ~10 s AEC residual logging cadence (125 × 80 ms = 10 s).
    _aec_frame_counter = 0
    _AEC_LOG_INTERVAL = 125
    # detector-config-hardening: count of consecutive raw frames scoring at
    # or above cfg.confidence, tracked in-loop (see the predict() call below
    # for why this is NOT delegated to openwakeword's own patience kwarg).
    _wake_patience_streak = 0

    # Arm the liveness clock before the first frame. If the capture device is
    # absent at startup, alsa_frames blocks in its reopen loop and no frame
    # ever arrives — without this, `_audio_loop_started` would stay false and
    # /health would report a permanent false 200, so the watchdog could never
    # restart a stuck-from-boot container. Stamping here makes the age grow
    # from loop entry so a never-ticking loop trips 503 after the threshold.
    note_audio_loop_tick()

    while True:
        # No-wake follow-up window. A prior turn's `/listen` response asked us
        # to re-arm capture WITHOUT OpenWakeWord until a deadline (the BBC
        # "what would you like to play?" prompt, etc.). Driven on the loop
        # thread (it consumes `frames`); armed off-thread by the alsa dispatch,
        # synchronously by the fixture dispatch. One hop: the window itself
        # never arms another.
        arm = take_pending_follow_up()
        superseded = False
        if arm is not None:
            # A superseding wake (a barge-in during the orchestrator's
            # response) advances the active epoch past the arm's originating
            # turn. Such an arm is stale: the newer turn now owns the listen
            # window + duck, so driving the window — and especially its
            # timeout `/listening/cancel` — would target the WRONG token.
            # Drop it (the orchestrator's epoch gate already supersedes the
            # stale turn). `epoch == 0` is unstamped/back-compat: not checkable.
            superseded = follow_up_arm_superseded(arm)
            if superseded:
                LOG.info(
                    "follow_up.superseded epoch=%d active=%d — dropping stale arm",
                    arm.epoch,
                    get_active_epoch(),
                )
        if arm is not None and not superseded and time.monotonic_ns() < arm.deadline_ns:
            _run_follow_up_window(
                cfg,
                frames,
                vad,
                capture_frames=capture_frames,
                arm=arm,
                listen_token=get_current_listen_token(),
            )
            # Per-turn cleanup, mirroring the wake-turn exit: reset the wake
            # model so the captured tail can't re-trigger, drop the in-capture
            # AEC residual, and flush any queued audio.
            if hasattr(model, "reset"):
                model.reset()
            _aec_frame_counter = 0
            _aec_residual.reset()
            _wake_patience_streak = 0
            flush_capture_queue()
            continue

        try:
            frame = next(frames)
        except StopIteration:
            LOG.info("input stream ended")
            return
        # Audio-loop liveness heartbeat: stamp once per consumed frame on this
        # (frame-consuming) thread so /health can distinguish a live loop from
        # one that has wedged while the unit still reports active. Never stamped
        # in the PortAudio callback — that would keep ticking even if the
        # detect loop itself were starved.
        note_audio_loop_tick()
        # Stamp each frame as it arrives so slice_from(T - PREROLL_MS) is precise.
        preroll.append(frame.copy(), time.monotonic_ns())

        # Periodic AEC residual emission: every 125 frames (~10 s), call
        # residual_rms_dbfs() and log iff residual data is available (stereo path).
        _aec_frame_counter += 1
        if _aec_frame_counter >= _AEC_LOG_INTERVAL:
            _aec_frame_counter = 0
            rms_db = residual_rms_dbfs()
            if rms_db is not None:
                LOG.info("aec.residual rms_db=%.1f", rms_db)

        # detector-config-hardening: patience is deliberately NOT implemented
        # via openwakeword's own `predict(patience=..., threshold=...)`
        # kwargs — in the installed 0.6.0, that mechanism reads
        # `self.prediction_buffer` (the PREVIOUS frames' post-patience,
        # already-zeroed scores) rather than raw scores, so the very first
        # high frame zeroes itself into history and every subsequent frame
        # sees only zeros in its lookback window: it can never fire again
        # (confirmed both by tracing model.py's predict() and empirically
        # against the installed Model — a sustained high score never returns
        # non-zero once patience is passed). We therefore track
        # N-consecutive-raw-scores-above-gate ourselves and call predict()
        # exactly as before.
        scores = model.predict(frame)
        best_score = max(scores.values()) if scores else 0.0
        if best_score < cfg.confidence:
            _wake_patience_streak = 0
            continue
        if cfg.wake_patience > 0:
            _wake_patience_streak += 1
            if _wake_patience_streak < cfg.wake_patience:
                continue
            _wake_patience_streak = 0

        wake_detect_ns = time.monotonic_ns()
        # Discard the partial pre-wake AEC residual window: it's <10 s and
        # the post-capture window will be contaminated by in-capture speech
        # unless we drop both the accumulator and the counter here, then
        # again at each exit path of the wake branch below.
        _aec_frame_counter = 0
        _aec_residual.reset()
        LOG.info(
            "wake detected model=%s confidence=%.3f capturing %d ms",
            cfg.model_name,
            best_score,
            cfg.capture_ms,
        )

        # wake-speaker-warmup: open the amplifier's input gate NOW, at the
        # earliest possible moment — before `/listening/start` and long before
        # the reply. Non-blocking; a no-op when disabled or already warm. If
        # `/listening/start` below reports audio was already playing, we stop
        # it again (redundant, harmless). See `start_warmup`.
        start_warmup(cfg)

        # Generate a fresh turn ID for this utterance.
        turn_id = new_turn_id()
        set_turn_id(turn_id)

        # Pause/duck active audio playback (alsa mode only) so capture isn't
        # contaminated by music/speech leaking through the same device. The
        # orchestrator decides between pause (resolver) and attenuate (chime).
        listen_token: object | None = None
        # Per-turn epoch echoed up on THIS turn's /listen. Kept as a local
        # (not read from the global) because the async dispatch thread may
        # run after the loop has moved on to a newer turn — the global would
        # then be the newer epoch. `0` = unstamped.
        epoch: int = 0
        if cfg.input_mode == "alsa":
            try:
                response = requests.post(
                    f"{cfg.orchestrator_url}/listening/start",
                    timeout=cfg.listening_start_timeout_s,
                )
                response.raise_for_status()
                try:
                    payload = response.json()
                    result = payload.get("result") or {}
                    # Capture the listen window's monotonic token so we
                    # can echo it back on `/listening/cancel`. Older
                    # orchestrator builds omit the field; absence falls
                    # back to "cancel whatever is current" on the
                    # orchestrator side (back-compat path).
                    listen_token = result.get("listen_token")
                    # Mirror the token so a follow-up window opened off this
                    # turn can cancel the listen window on a silent timeout.
                    set_current_listen_token(listen_token)
                    # Mirror the per-turn epoch. Set the global (latest turn,
                    # read by the /play-canned gate) AND keep the per-turn
                    # local to stamp on this turn's /listen.
                    epoch_val = result.get("epoch")
                    if isinstance(epoch_val, int) and epoch_val > 0:
                        epoch = epoch_val
                        set_active_epoch(epoch)
                    # wake-speaker-warmup: audio was already playing (BBC/
                    # Spotify paused, or a chime ducked) — the gate is already
                    # open, so the warm-up is redundant. Stop it.
                    if result.get("paused") is True or result.get("chime_ducked") is True:
                        stop_warmup()
                except (ValueError, AttributeError):
                    pass
            except requests.RequestException as err:
                LOG.warning(
                    "listening/start failed; proceeding without pause: %s", err
                )

        # Open capture immediately — no synchronous pre-capture cue. The
        # preroll ring buffer carries the wake phrase plus any leading
        # command audio into the dispatched WAV (orchestrator strips the
        # wake phrase post-ASR).
        preroll_slice = preroll.slice_from(
            wake_detect_ns - cfg.preroll_ms * 1_000_000
        )
        capture_open_ns = time.monotonic_ns()
        LOG.info(
            "wake.capture_open t_since_detect_ms=%d preroll_bytes=%d",
            (capture_open_ns - wake_detect_ns) // 1_000_000,
            int(preroll_slice.nbytes),
        )

        # voice-reliability/02-vad-short-command-endpointing: if speech was
        # still ongoing right at the wake→capture handoff (the preroll's
        # tail), relax window 1's min-speech gate to "any chunk counts" —
        # the sustained-speech evidence min_speech_ms normally requires live
        # was already supplied by the preroll. See
        # DEFAULT_VAD_PREROLL_BOUNDARY_MS for the corpus evidence and the
        # false-wake-corpus safety argument.
        #
        # alsa-only, matching the no-preroll framing of window 2 and the
        # existing preroll/boop semantics: fixture mode has no real preroll
        # ring buffer (no continuous mic stream, no `/listening/start`, no
        # boop), so neither mechanism should apply there — it would make
        # the "late-boop suppressed in fixture mode" behaviour depend on
        # incidental fixture WAV content instead of being fixed by mode.
        preroll_boundary_speech = False
        if cfg.input_mode == "alsa":
            preroll_boundary_speech = preroll_tail_has_speech(
                preroll_slice,
                threshold=cfg.vad_threshold,
                boundary_ms=cfg.vad_preroll_boundary_ms,
                probe_vad=boundary_probe_vad,
            )
            if cfg.vad_prime_from_preroll:
                # Prime the SAME `vad` instance window 1 is about to use —
                # must happen after the (independent, throwaway-VAD)
                # boundary check above and before vad_endpointed_capture
                # below, with no `vad.reset()` in between, or the priming
                # is discarded.
                prime_vad_with_preroll(vad, preroll_slice)
        window1_min_speech_ms = 0 if preroll_boundary_speech else cfg.vad_min_speech_ms

        with trace_span(
            "wake.capture",
            {
                "wake_confidence": round(float(best_score), 4),
                "wake_model": cfg.model_name,
                "preroll_bytes": int(preroll_slice.nbytes),
                "preroll_boundary_speech": bool(preroll_boundary_speech),
            },
        ) as span_attrs:
            captured, speech_seen, speech_ms, no_speech_bailed, first_speech_ns = (
                vad_endpointed_capture(
                    frames,
                    vad,
                    max_frames=capture_frames,
                    tail_ms=cfg.vad_tail_ms,
                    no_speech_ms=cfg.vad_no_speech_ms,
                    threshold=cfg.vad_threshold,
                    min_speech_ms=window1_min_speech_ms,
                )
            )
            span_attrs["vad_endpointed"] = bool(speech_seen and not no_speech_bailed)
            span_attrs["vad_speech_ms"] = int(speech_ms)
            span_attrs["vad_no_speech_bailed"] = bool(no_speech_bailed)
            # Wake-to-command gap: ms from the wake-detect event to the first
            # VAD chunk that crossed threshold in this live capture. Omitted
            # (not 0/-1) when no chunk crossed, so "no command" stays
            # distinguishable from "command at t=0".
            if first_speech_ns is not None:
                span_attrs["wake_to_command_gap_ms"] = (
                    first_speech_ns - wake_detect_ns
                ) // 1_000_000

        # Reset VAD state so the next utterance starts fresh.
        vad.reset()

        # wake-clip-corpus: spool this wake's audio (wake phrase via preroll +
        # first window) on EVERY detection — the no-speech bails are exactly
        # the false-wake corpus. Best-effort and off-thread for the upload;
        # never blocks or breaks the turn.
        if clip_spool is not None:
            clip_spool.save_async(
                preroll=preroll_slice,
                captured=captured,
                turn_id=turn_id,
                confidence=best_score,
            )

        # Decide what to do with this wake turn. The no-speech-bail decision
        # tree (late-boop second window / give-up) and the tick/ack
        # suppression rules are pure functions in turn_policy; this loop is the
        # driver that gathers facts, asks the policy, and enacts the returned
        # TurnAction. See the `wake-word-loop` spec.
        #
        # Post-AEC the preroll-rescue path is gone. The rare "wake fired late
        # on a fast one-shot, so the command lived in the preroll" case now
        # falls to the boop-then-listen second window (the user re-states after
        # the "go ahead" cue) rather than being rescued from the preroll —
        # cleaner now that AEC keeps the preroll free of playback bleed, and
        # the snappy 500 ms first-window bail keeps the boop prompt quick. So a
        # genuine no-speech bail always opens the second window.
        on_no_speech_path = no_speech_bailed or not speech_seen
        if on_no_speech_path:
            LOG.info(
                "wake.no_speech model=%s confidence=%.3f no_speech_ms=%d",
                cfg.model_name,
                best_score,
                cfg.vad_no_speech_ms,
            )

        action = decide_after_first_window(
            FirstWindowFacts(
                input_mode=cfg.input_mode,
                speech_seen=speech_seen,
                no_speech_bailed=no_speech_bailed,
                captured=bool(captured),
                late_boop_available=late_boop_available(),
            )
        )

        if action.kind == ActionKind.DISPATCH:
            _execute_dispatch(
                cfg,
                action,
                turn_id=turn_id,
                best_score=best_score,
                captured=captured,
                preroll_slice=preroll_slice,
                epoch=epoch,
            )
        elif action.kind == ActionKind.OPEN_SECOND_WINDOW:
            _run_second_window(
                cfg,
                frames,
                vad,
                capture_frames=capture_frames,
                turn_id=turn_id,
                best_score=best_score,
                wake_detect_ns=wake_detect_ns,
                listen_token=listen_token,
                epoch=epoch,
            )
        elif action.kind == ActionKind.GIVE_UP:
            # Late-boop suppressed (missing boop asset): terminal give-up,
            # release the orchestrator's listen window now.
            if action.cancel_listen:
                post_listening_cancel(cfg, listen_token)
        # ActionKind.NOTHING: speech-seen but nothing captured, or fixture-mode
        # no-speech — return to listening with no dispatch and no cancel.

        # Uniform per-turn cleanup (previously duplicated across ~5 exit
        # paths): reset the wake model so the captured tail doesn't immediately
        # re-trigger, and drop the in-capture R-channel residual so the next
        # idle 10 s window is clean.
        if hasattr(model, "reset"):
            model.reset()
        _aec_frame_counter = 0
        _aec_residual.reset()
        _wake_patience_streak = 0
        # Ghost-wake guard: flush any audio that buffered in the capture
        # queue DURING this turn (e.g. an impatient re-ask) so it cannot
        # drain into the detector as a spurious second wake. Complements the
        # model.reset() above (which suppresses the captured tail) by
        # clearing the queued backlog itself. A genuine new wake spoken after
        # this point fills the queue afresh and still triggers.
        flush_capture_queue()


def idle_forever() -> None:
    LOG.info("RADIOBOX_WAKE_ENABLED=false; idling without opening capture or detector")
    while True:
        time.sleep(3600)


def get_health_snapshot(cfg: Config) -> dict:
    """Return a runtime health snapshot for the wakeword service.
    
    This is a shared snapshot used by both the loopback /health endpoint
    and the health-check.sh checker. The payload matches the
    wake-word-loop spec contract with a nested orchestrator object.
    """
    orchestrator = {
        "reachable": False,
        "base_url": cfg.orchestrator_url,
    }
    
    result = {
        "running": True,
        "enabled": cfg.enabled,
        "input_mode": cfg.input_mode,
        "model": cfg.model_name,
        "confidence": cfg.confidence,
        "capture_ms": cfg.capture_ms,
        "vad_tail_ms": cfg.vad_tail_ms,
        "vad_no_speech_ms": cfg.vad_no_speech_ms,
        "ack_grace_ms": cfg.ack_grace_ms,
        "tick_enabled": cfg.tick_enabled,
        "tick_volume_db": cfg.tick_volume_db,
        "capture_device": cfg.capture_device,
        "capture_device_visible": False,
        "playback_device_visible": False,
        "orchestrator": orchestrator,
        "last_check": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    }

    # Audio-loop liveness. A stalled capture loop is the one condition that
    # drives /health to 503 (see do_GET); dependency degradations below
    # (orchestrator unreachable / disabled / fixture) stay HTTP 200.
    audio_loop_alive, last_tick_ms_ago = audio_loop_liveness(cfg.enabled)
    result["audio_loop_alive"] = audio_loop_alive
    result["audio_loop_last_tick_ms_ago"] = last_tick_ms_ago
    if not audio_loop_alive:
        result["reason"] = "audio_loop_stalled"
    
    # Query the device list once and derive both visibility flags from it. This
    # runs on every /health probe (which now gates container restarts), so a
    # single enumeration avoids cost and avoids two calls disagreeing if the
    # device list changes mid-probe.
    try:
        import sounddevice as sd
        devices = sd.query_devices()
    except Exception as err:
        LOG.debug("failed to query audio devices: %s", err)
        devices = []

    if cfg.input_mode == "alsa":
        result["capture_device_visible"] = any(
            dev.get("max_input_channels", 0) > 0 for dev in devices
        )
    result["playback_device_visible"] = any(
        dev.get("max_output_channels", 0) > 0 for dev in devices
    )
    
    # Check orchestrator reachability
    try:
        resp = requests.get(f"{cfg.orchestrator_url}/health", timeout=2)
        orchestrator["reachable"] = resp.status_code == 200
    except requests.RequestException as err:
        LOG.debug("orchestrator health check failed: %s", err)
    
    return result


def health_handler(cfg: Config):
    """Handle loopback /health requests."""
    snapshot = get_health_snapshot(cfg)
    return json.dumps(snapshot, indent=2)


def run_health_server(cfg: Config, port: int = 8081) -> None:
    """Run a loopback-only HTTP server for health checks + the timer-chime
    endpoints (voice-timers §4.1).

    Bound to 127.0.0.1 only. Endpoints:
    - GET  /health             — existing wakeword liveness probe
    - POST /chime/start        — play `wav_file` from CHIME_DIR (blocks)
    - POST /chime/stop         — interrupt any in-flight chime
    - POST /play-canned/<id>   — dispatch baked canned WAV (fire-and-forget)
    - POST /cancel-ack         — cancel pending deferred ack (Piper-fallback)
    """
    import http.server
    import socketserver

    class Handler(http.server.BaseHTTPRequestHandler):
        # Use threading so /chime/stop can be served while /chime/start
        # is blocked playing audio in another request thread.
        def log_message(self, format, *args):  # pragma: no cover - noisy
            return

        def _send_json(self, status: int, body: dict) -> None:
            payload = json.dumps(body).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

        def _read_json_body(self) -> dict:
            length = int(self.headers.get("Content-Length", "0") or "0")
            if length == 0:
                return {}
            raw = self.rfile.read(length)
            try:
                return json.loads(raw.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError):
                return {}

        def do_GET(self):
            if self.path == "/health":
                snapshot = get_health_snapshot(cfg)
                # Carve-out to the "always 200 when running" rule: a stalled
                # audio loop returns 503 so the container watchdog restarts it.
                # Dependency degradations keep audio_loop_alive=True → 200.
                status = 503 if snapshot.get("audio_loop_alive") is False else 200
                payload = json.dumps(snapshot, indent=2).encode("utf-8")
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)
                return
            self.send_response(404)
            self.send_header("Content-Type", "text/plain")
            self.end_headers()
            self.wfile.write(b"Not Found")

        def do_POST(self):
            if self.path == "/chime/start":
                body = self._read_json_body()
                wav = (body.get("wav_file") or "").strip()
                if not wav:
                    self._send_json(400, {"error": "missing_wav_file"})
                    return
                result = play_chime_blocking(wav)
                # 200 even if the WAV wasn't found — the orchestrator side
                # logs the error from the body. Surfacing as 4xx would
                # block the post-chime restore step in the coordinator.
                self._send_json(200, result)
                return
            if self.path == "/chime/stop":
                stopped = stop_chime()
                self._send_json(200, {"stopped": stopped})
                return
            if self.path == "/chime/duck":
                body = self._read_json_body()
                try:
                    delta_db = float(body.get("delta_db", 20))
                except (TypeError, ValueError):
                    self._send_json(400, {"error": "invalid_delta_db"})
                    return
                ducked = attenuate_chime(delta_db)
                self._send_json(200, {"ducked": ducked, "delta_db": delta_db})
                return
            if self.path == "/chime/restore":
                restored = restore_chime()
                self._send_json(200, {"restored": restored})
                return
            if self.path == "/cancel-ack":
                # Orchestrator signals that the response will be Piper-
                # rendered prose (doesn't route through the satellite),
                # so the deferred speech ack must be suppressed.
                # Idempotent: a no-op when no timer is armed.
                cancel_pending_ack("orchestrator_speech")
                # wake-speaker-warmup: deliberately do NOT stop the warm-up
                # here. `/cancel-ack` is POSTed by the orchestrator BEFORE it
                # invokes Piper (see confirmation.rs), so synthesis + the
                # piper container's own playback dispatch still add ~100-500 ms
                # before the first phoneme reaches the sink. Tearing the
                # warm-up down at this point would reopen exactly the head-gap
                # this feature closes. The warm-up instead ends at its bounded
                # asset length (≥ the spec's ≥6 s timeout), bridging that gap;
                # the low-level overlap under the reply is inaudible (design
                # Decision 2/Risks).
                self.send_response(202)
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            if self.path.startswith("/play-canned/"):
                parsed = urllib.parse.urlsplit(self.path)
                phrase_id = parsed.path[len("/play-canned/"):]
                qs = urllib.parse.parse_qs(parsed.query)
                try:
                    request_epoch = int(qs["epoch"][0]) if "epoch" in qs else 0
                except (ValueError, IndexError):
                    request_epoch = 0
                if not _CANNED_BY_ID:
                    self._send_json(503, {"error": "manifest_empty"})
                    return
                active = get_active_epoch()
                if _stale_epoch_drop(request_epoch, active):
                    LOG.warning(
                        "play_canned dropped stale epoch: request=%d active=%d id=%s",
                        request_epoch, active, phrase_id,
                    )
                    self._send_json(202, {"id": phrase_id, "dispatched": False,
                                          "dropped": "stale_epoch",
                                          "request_epoch": request_epoch,
                                          "active_epoch": active})
                    return
                # defer-speech-ack-with-tick: any orchestrator-driven
                # canned result cancels the pending deferred speech ack
                # BEFORE the result WAV is dispatched. Idempotent and a
                # no-op when no ack is pending (after-boop / preroll-only
                # branches that suppress scheduling).
                cancel_pending_ack("play_canned")
                # wake-speaker-warmup: the canned result is the handoff — stop
                # the warm-up (the gate it opened stays open for the reply).
                stop_warmup()
                if play_canned_by_id(phrase_id, request_epoch):
                    self._send_json(202, {"id": phrase_id, "dispatched": True})
                else:
                    self._send_json(404, {"error": "unknown_canned_id", "id": phrase_id})
                return
            self.send_response(404)
            self.send_header("Content-Type", "text/plain")
            self.end_headers()
            self.wfile.write(b"Not Found")

    class LoopbackThreadedServer(socketserver.ThreadingMixIn, socketserver.TCPServer):
        allow_reuse_address = True
        daemon_threads = True

    server = LoopbackThreadedServer(("127.0.0.1", port), Handler)
    LOG.info("wakeword /health + /chime server listening on 127.0.0.1:%d", port)

    try:
        server.serve_forever()
    except KeyboardInterrupt:
        LOG.info("health server interrupted")
    finally:
        server.shutdown()


def main() -> int:
    logging.basicConfig(
        level=os.environ.get("RADIOBOX_WAKE_LOG_LEVEL", "INFO").upper(),
        format="%(asctime)s %(levelname)s %(name)s %(message)s",
    )
    try:
        cfg = load_config()
    except RuntimeError as err:
        LOG.error("config error: %s", err)
        return 2

    LOG.info(
        "radiobox-wakeword starting input=%s source=%s model=%s capture_ms=%d enabled=%s",
        cfg.input_mode,
        cfg.capture_device if cfg.input_mode == "alsa" else cfg.fixture_path,
        cfg.model_name,
        cfg.capture_ms,
        cfg.enabled,
    )

    # voice-timers §5.4 — runtime check that the configured default chime
    # file actually exists in the image. Image build also checks (in the
    # Containerfile) but operators can override RADIOBOX_CHIME_FILE to a
    # name that isn't shipped — this catches that misconfig at startup.
    default_chime = os.environ.get("RADIOBOX_CHIME_FILE", "timer-fire.wav")
    chime_path = CHIME_DIR / default_chime
    if not chime_path.exists():
        LOG.warning(
            "voice-timers §5.4: configured chime %r not found at %s; "
            "/chime/start will return chime_wav_not_found until fixed",
            default_chime, CHIME_DIR,
        )

    # Start the health server in ALL modes (including disabled) so the
    # container healthcheck always has an endpoint to probe. In disabled mode
    # audio_loop_liveness() reports alive (enabled=False), so /health returns
    # 200 and HealthOnFailure=kill does not thrash a deliberately-disabled
    # deployment. Must be started before the disabled idle path below.
    health_thread = threading.Thread(
        target=run_health_server,
        args=(cfg,),
        daemon=True,
        name="wakeword-health-server"
    )
    health_thread.start()

    if not cfg.enabled:
        idle_forever()
        return 0

    try:
        run_loop(cfg)
    except KeyboardInterrupt:
        LOG.info("interrupted, exiting")
        return 0
    except Exception:
        LOG.exception("fatal error in run loop")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
