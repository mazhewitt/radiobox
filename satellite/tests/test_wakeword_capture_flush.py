"""Capture-queue flush / ghost-wake guard (reify-conversation-entity Group 4).

A turn dispatched while the user re-asks leaves the re-ask audio buffered in
the drop-oldest capture queue. Without a flush, the loop drains that backlog
after the turn and it replays as a spurious second wake → two overlapping
responses. The per-turn cleanup flushes the queue so the buffered audio is
discarded, while a genuinely new wake spoken AFTER the turn still triggers.
"""
from __future__ import annotations

import queue
import wave
from pathlib import Path

import numpy as np
import pytest

import config
import capture
import dispatch
import detect_loop
import wakeword
from config import Config


def _write_silence_wav(path: Path, duration_ms: int = 600) -> None:
    samples = np.zeros(capture.SAMPLE_RATE * duration_ms // 1000, dtype=np.int16)
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(capture.SAMPLE_RATE)
        wf.writeframes(samples.tobytes())


@pytest.fixture(autouse=True)
def _reset_capture_queue():
    saved = capture._capture_queue
    capture._capture_queue = None
    yield
    capture._capture_queue = saved


# ---- flush_capture_queue mechanism ----


def test_flush_drops_all_buffered_frames():
    q: queue.Queue = queue.Queue(maxsize=64)
    for _ in range(10):  # simulate a re-ask buffered during the turn
        q.put_nowait(np.zeros(1, dtype=np.int16))
    capture._capture_queue = q

    dropped = capture.flush_capture_queue()

    assert dropped == 10
    assert q.empty(), "buffered re-ask audio must be gone (no ghost wake)"


def test_flush_is_noop_without_a_live_queue():
    capture._capture_queue = None  # fixture mode
    assert capture.flush_capture_queue() == 0


def test_flush_preserves_frames_arriving_after_it():
    # Task 4.3: the flush clears only the backlog; a genuine new wake spoken
    # after the turn fills the queue afresh and must still be delivered.
    q: queue.Queue = queue.Queue(maxsize=64)
    for _ in range(5):
        q.put_nowait(np.zeros(1, dtype=np.int16))
    capture._capture_queue = q

    assert capture.flush_capture_queue() == 5
    assert q.empty()

    # New wake audio arrives after the flush.
    fresh = np.ones(1, dtype=np.int16)
    q.put_nowait(fresh)
    assert q.get_nowait() is fresh, "post-flush frames are untouched"


# ---- run_loop wiring ----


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


def _fixture_cfg(fixture_path: Path) -> Config:
    return Config(
        enabled=True,
        input_mode="fixture",
        capture_device="default",
        fixture_path=fixture_path,
        model_name="hey_jarvis",
        confidence=0.5,
        capture_ms=4000,
        orchestrator_url="http://127.0.0.1:9999",
        request_timeout_s=30,
        listening_start_timeout_s=0.5,
        vad_no_speech_ms=200,
    )


def test_run_loop_flushes_capture_queue_after_a_turn(monkeypatch, tmp_path):
    """Every turn (here a no-speech turn over a programmatic silence fixture)
    must reach the per-turn cleanup's flush — no dependency on a disk asset."""
    silence = tmp_path / "silence.wav"
    _write_silence_wav(silence)
    cfg = _fixture_cfg(silence)
    flush_calls: list = []

    def fake_dispatch(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0):
        pass

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch, "dispatch", fake_dispatch)
        m.setattr(
            capture, "flush_capture_queue", lambda: flush_calls.append(True) or 0
        )
        detect_loop.run_loop(cfg)

    assert len(flush_calls) >= 1, "per-turn cleanup must flush the capture queue"
