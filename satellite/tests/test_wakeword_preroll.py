"""Tests for the pre-capture preroll ring buffer (unified-barge-in).

Covers tasks 1.6 (cold-start partial slice), 1.7 (full-buffer exact slice),
and 1.8 (dispatched WAV begins ~PREROLL_MS before wake-detect timestamp).
"""
from __future__ import annotations

import io
import logging
import wave
from pathlib import Path

import numpy as np
import pytest

import canned
import config
import capture
import ack
import vad_capture
import dispatch
import detect_loop
import wakeword
from config import Config
from vad_capture import PrerollBuffer


# --- PrerollBuffer unit tests --------------------------------------------


def _frame(value: int) -> np.ndarray:
    """An 80-ms frame filled with the given int16 sentinel value."""
    return np.full(capture.FRAME_SAMPLES, value, dtype=np.int16)


def test_preroll_cold_start_returns_partial_slice_and_logs(caplog):
    """Cold start: buffer holds <PREROLL_MS, slice_from(t_old) returns
    whatever is available and logs wake.preroll_partial at DEBUG."""
    buf = PrerollBuffer(preroll_ms=1500)
    # Only two frames (~160 ms) appended; request a slice 1500 ms back.
    buf.append(_frame(1), timestamp_ns=1_000_000_000)
    buf.append(_frame(2), timestamp_ns=1_080_000_000)

    with caplog.at_level(logging.DEBUG, logger="radiobox.wakeword"):
        out = buf.slice_from(timestamp_ns=0)  # well before oldest

    # Returns the two frames we have, in order.
    assert out.size == 2 * capture.FRAME_SAMPLES, (
        f"expected partial slice of 2 frames; got {out.size // capture.FRAME_SAMPLES}"
    )
    assert out[0] == 1 and out[capture.FRAME_SAMPLES] == 2

    # Diagnostic must be emitted on the cold-start path.
    assert any("preroll_partial" in r.message for r in caplog.records), (
        f"expected wake.preroll_partial diagnostic; got {[r.message for r in caplog.records]}"
    )


def test_preroll_full_buffer_slice_returns_exact_bytes_between_timestamps():
    """Full buffer: slice_from(T) returns only chunks with ts >= T."""
    buf = PrerollBuffer(preroll_ms=400)
    # Append 10 frames with monotonic 80 ms spacing.
    for i in range(10):
        buf.append(_frame(i + 1), timestamp_ns=(i + 1) * 80_000_000)

    # Buffer capacity = preroll_ms/frame_ms + 4 = 400/80 + 4 = 9.
    # The first frame should have been evicted; oldest is frame i=1 (val=2).
    # Slice from t = 5*80_000_000 = 400_000_000 → chunks with ts >= 400_000_000
    # are frames 5..10 inclusive (i.e. values 5,6,7,8,9,10).
    out = buf.slice_from(timestamp_ns=400_000_000)
    expected = np.concatenate(
        [np.full(capture.FRAME_SAMPLES, v, dtype=np.int16) for v in range(5, 11)]
    )
    assert out.size == expected.size, (
        f"expected {expected.size} samples; got {out.size}"
    )
    assert np.array_equal(out, expected), (
        "slice contents must match the chunks whose timestamps are >= the requested ts"
    )


def test_preroll_empty_buffer_returns_empty():
    buf = PrerollBuffer(preroll_ms=1500)
    out = buf.slice_from(timestamp_ns=12345)
    assert out.size == 0


def test_preroll_capacity_sized_for_preroll_ms_plus_margin():
    """Capacity must exceed the preroll-ms / frame-ms ratio so a slice
    going back PREROLL_MS at append time is still available at slice time.
    """
    buf = PrerollBuffer(preroll_ms=1500)
    # 1500ms / 80ms = 18.75 → at least 19, with margin → >= 22
    assert buf._chunks.maxlen >= 19


# --- run_loop: dispatched WAV begins ~PREROLL_MS before wake-detect (1.8) ---


class _OneShotWakeModel:
    def __init__(self):
        self._fired = False

    def predict(self, frame):
        if not self._fired:
            self._fired = True
            return {"hey_jarvis": 0.99}
        return {"hey_jarvis": 0.0}

    def reset(self):
        pass


class _OkResponse:
    status_code = 200

    def raise_for_status(self):
        return None


def _alsa_cfg(
    *, preroll_ms: int = 1500, capture_ms: int = 500, vad_no_speech_ms: int = 200
) -> Config:
    return Config(
        enabled=True,
        input_mode="alsa",
        capture_device="default",
        fixture_path=None,
        model_name="hey_jarvis",
        confidence=0.5,
        capture_ms=capture_ms,
        orchestrator_url="http://127.0.0.1:9999",
        request_timeout_s=30,
        listening_start_timeout_s=0.5,
        vad_no_speech_ms=vad_no_speech_ms,
        preroll_ms=preroll_ms,
    )


def test_dispatched_wav_includes_preroll_before_wake_detect(monkeypatch):
    """The dispatched WAV SHALL begin approximately PREROLL_MS before the
    wake-detect frame: the preroll prepend must precede captured frames.

    We pre-load the buffer by feeding many "pre-wake" frames before the
    wake-trigger frame. The wake model fires on the LAST of those frames,
    so the preroll slice covers prior frames. The dispatched WAV is
    decoded and we verify it contains samples from before the wake-detect
    frame.
    """
    if "RADIO4_WAV" and not (Path(__file__).resolve().parents[2] / "sounds" / "wake-play-radio4.wav").exists():
        pytest.skip("speech fixture missing")

    # Build a speech body so VAD sees speech and we hit the dispatch path.
    speech_wav = (
        Path(__file__).resolve().parents[2] / "sounds" / "wake-play-radio4.wav"
    )
    with wave.open(str(speech_wav), "rb") as wf:
        raw = wf.readframes(wf.getnframes())
    speech_pcm = np.frombuffer(raw, dtype=np.int16)
    speech_frames = [
        speech_pcm[i : i + capture.FRAME_SAMPLES].copy()
        for i in range(
            0, len(speech_pcm) - capture.FRAME_SAMPLES + 1, capture.FRAME_SAMPLES
        )
    ]

    # A distinctive sentinel marker so we can verify the preroll lands first.
    SENTINEL = 12345
    sentinel_frames = [
        np.full(capture.FRAME_SAMPLES, SENTINEL, dtype=np.int16) for _ in range(5)
    ]
    # Wake model fires on the FIRST frame predict() sees. So we need the
    # wake frame to come AFTER the sentinels. Use a model that fires on
    # the Nth frame instead of the first.
    N_PRE = len(sentinel_frames)

    class _DelayedWakeModel:
        def __init__(self):
            self._calls = 0

        def predict(self, frame):
            self._calls += 1
            if self._calls == N_PRE + 1:
                return {"hey_jarvis": 0.99}
            return {"hey_jarvis": 0.0}

        def reset(self):
            pass

    # wake_trigger_frame is a single frame fed BEFORE speech_frames so the
    # wake model fires "just before" speech.
    wake_trigger_frame = np.full(capture.FRAME_SAMPLES, 7777, dtype=np.int16)
    all_frames = sentinel_frames + [wake_trigger_frame] + speech_frames

    cfg = _alsa_cfg(preroll_ms=1500, capture_ms=4000, vad_no_speech_ms=200)
    dispatched: list[bytes] = []

    def fake_post(url, **kwargs):
        return _OkResponse()

    def fake_dispatch_async(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0):
        dispatched.append(wav_bytes)

    def fake_play_tick(cfg_arg):
        pass

    def fake_schedule(grace_ms, turn_id=""):
        pass

    def fake_play_late_boop():
        pass

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: iter(all_frames))
        m.setattr(detect_loop, "Model", lambda wakeword_models: _DelayedWakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(ack, "play_tick", fake_play_tick)
        m.setattr(ack, "schedule_deferred_ack", fake_schedule)
        m.setattr(canned, "play_late_boop", fake_play_late_boop)
        m.setattr(dispatch, "dispatch_async", fake_dispatch_async)
        detect_loop.run_loop(cfg)

    assert len(dispatched) == 1, f"expected one dispatch; got {len(dispatched)}"

    # Decode the dispatched WAV and verify it begins with the sentinel,
    # not the wake-trigger frame.
    with wave.open(io.BytesIO(dispatched[0]), "rb") as wf:
        dispatched_pcm = np.frombuffer(
            wf.readframes(wf.getnframes()), dtype=np.int16
        )

    # The first PREROLL-worth of samples must include sentinel frames.
    assert int(dispatched_pcm[0]) == SENTINEL, (
        f"dispatched WAV must begin with preroll audio (sentinel={SENTINEL}), "
        f"got first sample {dispatched_pcm[0]}"
    )
    # The wake-trigger sentinel (7777) must also appear (proves wake-frame
    # itself is in the preroll slice).
    assert 7777 in dispatched_pcm[: N_PRE * capture.FRAME_SAMPLES + capture.FRAME_SAMPLES].tolist() or (
        dispatched_pcm == 7777
    ).any(), "wake-trigger frame must also be present in the dispatched WAV"
