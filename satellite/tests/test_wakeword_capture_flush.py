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

import capture
import dispatch
import detect_loop
from config import Config
from tests.conftest import build_cfg


def _write_silence_wav(path: Path, duration_ms: int = 600) -> None:
    samples = np.zeros(capture.SAMPLE_RATE * duration_ms // 1000, dtype=np.int16)
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(capture.SAMPLE_RATE)
        wf.writeframes(samples.tobytes())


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
    return build_cfg(
        input_mode="fixture",
        fixture_path=fixture_path,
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


# ---- clip tail continuity (.scratch/satellite-post-wake-endpointing/01) ----
#
# The flush runs at the end of every turn, while the wake clip's 1500 ms tail
# may still be filling. Audio the guard drops must still reach that tail, in
# capture order, or the clip has a silent splice right after window 1 -- the
# exact span sibling issue 02 is decided from.


def test_flush_hands_unyielded_remainder_then_queue_to_sink_in_order(monkeypatch):
    q: queue.Queue = queue.Queue(maxsize=64)
    q.put_nowait(np.full(100, 2, dtype=np.int16))
    q.put_nowait(np.full(100, 3, dtype=np.int16))
    backlog = capture._CaptureBacklog()
    backlog.buf = np.full(50, 1, dtype=np.int16)
    monkeypatch.setattr(capture, "_capture_queue", q)
    monkeypatch.setattr(capture, "_capture_backlog", backlog)

    got: list = []
    dropped = capture.flush_capture_queue(sink=got.append)

    assert dropped == 2
    assert np.concatenate(got).tolist() == [1] * 50 + [2] * 100 + [3] * 100
    assert q.empty() and backlog.buf.size == 0


def test_flush_without_sink_leaves_the_remainder_for_the_detector(monkeypatch):
    # Default path unchanged: no pending tail -> only the queue is dropped.
    q: queue.Queue = queue.Queue(maxsize=64)
    q.put_nowait(np.full(10, 2, dtype=np.int16))
    backlog = capture._CaptureBacklog()
    backlog.buf = np.full(50, 1, dtype=np.int16)
    monkeypatch.setattr(capture, "_capture_queue", q)
    monkeypatch.setattr(capture, "_capture_backlog", backlog)

    assert capture.flush_capture_queue() == 1
    assert backlog.buf.size == 50


def test_alsa_frames_remainder_goes_to_the_sink_not_the_detector(monkeypatch):
    """A suspended capture generator still holds the unyielded rest of its
    current chunk. With a sink, the flush takes it (it precedes the queued
    chunks in time) so the tail stays in order and the detector resumes on
    post-flush audio only."""
    from unittest.mock import patch

    F = capture.FRAME_SAMPLES
    callbacks: list = []

    class FakeStream:
        def __init__(self, **kwargs):
            callbacks.append(kwargs["callback"])

        def __enter__(self):
            return self

        def __exit__(self, *a):
            return False

    def deliver(samples):
        callbacks[-1](samples.reshape(-1, 1), samples.size, None, None)

    monkeypatch.setattr(capture, "READ_TIMEOUT_S", 5.0)
    with patch("sounddevice.InputStream", FakeStream):
        gen = capture.alsa_frames("dev", hardware_aec=False)
        # Prime the generator so the stream is open and the callback known.
        import threading

        threading.Timer(
            0.05, lambda: deliver(np.arange(F * 5 // 2, dtype=np.int16))
        ).start()
        first = next(gen)
        assert first.tolist() == list(range(F))
        deliver(np.full(F, -7, dtype=np.int16))  # queued during the turn

        got: list = []
        capture.flush_capture_queue(sink=got.append)
        assert np.concatenate(got).tolist() == (
            list(range(F, F * 5 // 2)) + [-7] * F
        )

        deliver(np.full(F, 9, dtype=np.int16))  # post-turn audio
        assert (next(gen) == 9).all(), "detector must not see flushed audio"


def test_per_turn_cleanup_feeds_flushed_audio_into_the_pending_tail(
    monkeypatch, tmp_path
):
    import wake_clips

    q: queue.Queue = queue.Queue(maxsize=64)
    for v in (5, 6):
        q.put_nowait(np.full(capture.FRAME_SAMPLES, v, dtype=np.int16))
    monkeypatch.setattr(capture, "_capture_queue", q)
    monkeypatch.setattr(capture, "_capture_backlog", capture._CaptureBacklog())

    spool = wake_clips.ClipSpool(spool_dir=tmp_path)
    spool.begin_tail_clip(
        preroll=np.full(100, 1, dtype=np.int16),
        captured=[np.full(100, 2, dtype=np.int16)],
        turn_id="t",
        confidence=0.5,
    )
    detect_loop._per_turn_cleanup(_OneShotWakeModel(), clip_spool=spool)
    assert q.empty(), "ghost-wake guard still drops the queue"
    for f in spool.tee_frames(
        iter([np.full(capture.FRAME_SAMPLES, 8, dtype=np.int16)] * 20)
    ):
        pass

    (path,) = list(tmp_path.glob("*.wav"))
    with wave.open(str(path), "rb") as wf:
        data = np.frombuffer(wf.readframes(wf.getnframes()), dtype=np.int16)
    F = capture.FRAME_SAMPLES
    tail = data[200:]
    assert tail.size == capture.SAMPLE_RATE * 1500 // 1000
    assert (tail[:F] == 5).all() and (tail[F : 2 * F] == 6).all()
    assert (tail[2 * F :] == 8).all()


def test_per_turn_cleanup_without_a_pending_tail_flushes_as_before(monkeypatch):
    calls: list = []
    monkeypatch.setattr(
        capture, "flush_capture_queue", lambda *a, **kw: calls.append((a, kw)) or 0
    )

    class _Idle:
        def pending_tail_sink(self):
            return None

    detect_loop._per_turn_cleanup(_OneShotWakeModel(), clip_spool=_Idle())
    detect_loop._per_turn_cleanup(_OneShotWakeModel())
    assert calls == [((), {}), ((), {})]


# ---- loop level: retry audio buffered during a turn vs a fresh wake ----
#
# A live-shaped frame source: frames come out of the same queue the flush
# drains (capture._capture_queue), exactly like alsa_frames. The detector
# fires on marked frames; the synchronous (fixture-mode) dispatch is the
# in-flight turn, during which the user's re-ask lands in the queue.

_WAKE = 1000  # the live turn's wake phrase
_RETRY = 2000  # the re-ask buffered while the turn is in flight
_FRESH = 3000  # a new wake phrase spoken after the turn completed


def _frame(value: int) -> np.ndarray:
    return np.full(capture.FRAME_SAMPLES, value, dtype=np.int16)


class _MarkedWakeModel:
    """Fires on any marked frame; records every frame value it scored."""

    def __init__(self):
        self.seen: list[int] = []

    def predict(self, frame):
        self.seen.append(int(frame[0]))
        return {"hey_jarvis": 0.99 if frame[0] != 0 else 0.0}

    def reset(self):
        pass


def _run_ghost_wake_loop(monkeypatch, tmp_path, *, fresh_wake_after_turn):
    silence = tmp_path / "silence.wav"
    _write_silence_wav(silence)
    cfg = _fixture_cfg(silence)
    q: queue.Queue = queue.Queue(maxsize=256)
    for v in [0, _WAKE] + [0] * 5:
        q.put_nowait(_frame(v))
    model = _MarkedWakeModel()
    dispatched: list[str] = []
    windows_opened: list[list[int]] = []
    fresh_sent = []

    def live_frames(_path):
        while True:
            try:
                yield q.get_nowait()
            except queue.Empty:
                if fresh_wake_after_turn and dispatched and not fresh_sent:
                    fresh_sent.append(True)
                    for v in [0, _FRESH] + [0] * 5:
                        q.put_nowait(_frame(v))
                    continue
                return

    def fake_capture(frames_iter, vad, **kwargs):
        captured = [next(frames_iter) for _ in range(3)]
        windows_opened.append([int(f[0]) for f in captured])
        return captured, True, 2000, False, None

    def fake_dispatch(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0):
        dispatched.append(turn_id)
        if len(dispatched) == 1:
            # The user re-asks while this turn is in flight.
            for v in [0, _RETRY] + [0] * 5:
                q.put_nowait(_frame(v))

    import ack
    import vad_capture

    monkeypatch.setattr(capture, "_capture_queue", q)
    monkeypatch.setattr(capture, "_capture_backlog", None)
    monkeypatch.setattr(capture, "fixture_frames", live_frames)
    monkeypatch.setattr(detect_loop, "Model", lambda **kw: model)
    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", fake_capture)
    monkeypatch.setattr(dispatch, "dispatch", fake_dispatch)
    monkeypatch.setattr(ack, "play_tick", lambda *a, **kw: None)
    monkeypatch.setattr(ack, "schedule_deferred_ack", lambda *a, **kw: None)

    detect_loop.run_loop(cfg)
    return model, dispatched, windows_opened, q


# spec: wake-word-loop/buffered-retry-audio-does-not-replay-as-a-ghost-wake
def test_buffered_retry_audio_is_flushed_not_replayed_as_a_ghost_wake(
    monkeypatch, tmp_path
):
    model, dispatched, windows_opened, q = _run_ghost_wake_loop(
        monkeypatch, tmp_path, fresh_wake_after_turn=False
    )

    assert q.empty(), "the buffered capture queue is flushed after the turn"
    assert _RETRY not in model.seen, "retry audio never reaches the detector"
    assert len(windows_opened) == 1, "no second wake, so no second capture"
    assert len(dispatched) == 1, "exactly one response (the live turn's)"


# spec: wake-word-loop/a-genuinely-new-wake-after-the-turn-still-triggers
def test_a_genuinely_new_wake_after_the_flush_still_triggers(
    monkeypatch, tmp_path
):
    model, dispatched, windows_opened, q = _run_ghost_wake_loop(
        monkeypatch, tmp_path, fresh_wake_after_turn=True
    )

    assert _RETRY not in model.seen, "the turn's backlog was flushed"
    assert _FRESH in model.seen, "the fresh wake reaches the detector"
    assert len(windows_opened) == 2, "the fresh wake opens a capture window"
    assert windows_opened[1] == [0] * 3, "window 2 captures post-wake audio"
    assert len(dispatched) == 2 and dispatched[0] != dispatched[1]
