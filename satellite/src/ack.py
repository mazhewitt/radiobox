"""Speech-end tick and deferred speech ack (defer-speech-ack-with-tick).

Owns the single pending-ack slot: the tick fired at speech-end and the ack
WAV scheduled behind a grace window, cancelled when a result-bearing dispatch
arrives first. Split out of ``wakeword.py``; behaviour is unchanged.
"""
from __future__ import annotations

import logging
import tempfile
import threading
import time
import wave
from pathlib import Path

import numpy as np

import audio_playback
import canned
import config

LOG = logging.getLogger("radiobox.wakeword")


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
            audio_playback._play_wav_blocking(path)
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
            audio_playback._play_wav_blocking(tmp_path)
        finally:
            try:
                tmp_path.unlink()
            except OSError:
                pass
    except Exception as err:
        LOG.warning("tick.playback_failed err=%s", err)


def play_tick(cfg: config.Config) -> None:
    """Fire-and-forget speech-end tick on the canned-ack ALSA sink.

    No-op when `RADIOBOX_TICK_ENABLED=false` or when the tick asset is
    missing from the canned manifest (logs nothing in the missing case —
    operators can spot it via the warning emitted at manifest load time).
    """
    if not cfg.tick_enabled:
        return
    path = canned._CANNED_BY_ID.get("tick")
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
    path = canned._select_ack_path()
    if path is None:
        return
    with _pending_ack_lock:
        if _pending_ack_timer is not timer_ref:
            return
        _pending_ack_fire_ts = time.monotonic()
        turn_id = _pending_ack_turn_id
    LOG.info("ack.fired_deferred path=%s turn_id=%s", path.name, turn_id)
    try:
        audio_playback._play_wav_blocking(path)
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
    if not canned._ACK_PATHS:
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
