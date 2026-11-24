"""Timer-chime assets, state and playback backends (voice-timers §4.2/4.3).

Owns the chime configuration, the warm-up lead-in generator, the chime
playback state and the sounddevice/aplay backends; the control surface lives
in ``chime_control``. Split out of ``wakeword.py``, behaviour unchanged.
"""
from __future__ import annotations

import logging
import os
import subprocess
import tempfile
import threading
import time
import wave
from pathlib import Path

import numpy as np
import sounddevice as sd

import audio_playback

LOG = logging.getLogger("radiobox.wakeword")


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
# open before the first beep. Gated by the same `Config.warmup_enabled` flag as
# the wake path; callers pass it in as `warmup_enabled`.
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


# State protecting the chime backend so /chime/stop can interrupt
# /chime/start mid-playback. Two backends are tried in order:
#  1. sounddevice (PortAudio) — matches the canned-ack working path on
#     Pi (where dmix-via-aplay is silently broken — see voice-timers
#     follow-up). Audible without going through the dmix layer.
#  2. aplay subprocess (CHIME_DEVICE alias) — fallback for environments
#     where PortAudio isn't available or fails to open the device.
_chime_lock = threading.Lock()
_chime_process: subprocess.Popen | None = None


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
# Bumped (under _chime_lock) by /chime/duck and /chime/restore before they
# stop-and-replay the chime. The playing thread's sd.wait() returns on that
# stop; a changed generation tells it the chime lives on in the replay, so it
# waits for the replay instead of clearing the chime state.
_chime_sd_replay_gen: int = 0
# Set once the replay's sd.play has been issued (or has failed).
_chime_sd_replay_started = threading.Event()
_chime_sd_replay_started.set()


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


def _play_chime_via_sounddevice(path: Path, *, warmup_enabled: bool = False) -> dict | None:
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
    if warmup_enabled and wav_channels == 1 and wav_width == 2:
        arr = np.concatenate([_warmup_lead_in_pcm(wav_rate), arr])

    # Resample to the device's native rate if known. The C50 USB DAC's
    # PortAudio default is 48 kHz; chime WAVs are typically 16 kHz.
    # PortAudio's `OutputStream` refuses to open at unsupported rates
    # ("Invalid sample rate" PaErrorCode -9997), so we MUST match the
    # device rate or accept that path's failure (caller falls back to
    # aplay).
    device_rate = audio_playback._device_default_samplerate()
    play_rate = wav_rate
    play_arr = arr
    if device_rate and device_rate != wav_rate:
        play_arr = audio_playback._resample_to_int16(arr, wav_rate, device_rate)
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
        with _chime_lock:
            seen_gen = _chime_sd_replay_gen
        sd.play(play_arr, samplerate=play_rate)
        auto_silence.start()
        sd.wait()
        # A duck or restore stopped the stream to replay it: follow the
        # replay to its end rather than ending the chime here.
        while True:
            with _chime_lock:
                gen = _chime_sd_replay_gen
                replay_started = _chime_sd_replay_started
            if gen == seen_gen:
                break
            replay_started.wait(timeout=1.0)
            seen_gen = gen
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


def _play_chime_via_aplay(path: Path, *, warmup_enabled: bool = False) -> dict:
    """Fallback path: shell out to aplay. Used only when sounddevice
    failed (e.g. no PortAudio backend reachable). Goes through the ALSA
    `CHIME_DEVICE` alias which on Pi is `plug_XVF3800`; on hosts where
    dmix works, this is the canonical path."""
    play_path = path
    lead_tmp: Path | None = None
    if warmup_enabled:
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
