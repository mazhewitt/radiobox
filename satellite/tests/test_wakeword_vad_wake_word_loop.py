"""wake-word-loop: run_loop-level proofs of the window-1 hard cap and the
cold-start preroll slice.

Both tests drive the real `detect_loop.run_loop` -> `wake_turn.handle_wake_turn`
-> `vad_capture.vad_endpointed_capture` path. Only the edges are doubled: the
ALSA frame source, the wake model, the Silero VAD (a double that scores every
chunk as speech, i.e. "the user keeps speaking"), the orchestrator HTTP calls
and the cue players.
"""
from __future__ import annotations

import io
import logging
import wave

import numpy as np

import ack
import capture
import dispatch
import detect_loop
from tests.conftest import FakeWakeModel, build_cfg


class _AlwaysSpeechVad:
    """Silero double: every chunk is confidently speech, so no trailing
    silence is ever observed and only the hard cap can end the capture."""

    def process_array(self, _chunk):
        return 0.99

    def reset(self):
        pass


def _drive_run_loop(monkeypatch, cfg, *, n_frames: int):
    """Run run_loop over `n_frames` speech frames; the wake fires on frame 1.

    Returns (dispatched WAV sample counts, tick calls, deferred-ack grace
    values, frames consumed by the loop)."""
    t = np.arange(capture.FRAME_SAMPLES, dtype=np.float32) / capture.SAMPLE_RATE
    speech = (np.sin(2 * np.pi * 220 * t) * 12000).astype(np.int16)
    consumed = {"n": 0}

    def frames():
        for _ in range(n_frames):
            consumed["n"] += 1
            yield speech.copy()

    frames_iter = frames()
    dispatched: list[int] = []
    ticks: list[object] = []
    acks: list[int] = []

    def fake_dispatch_async(cfg_arg, wav_bytes, *, confidence, **_kw):
        with wave.open(io.BytesIO(wav_bytes), "rb") as w:
            dispatched.append(w.getnframes())

    def fake_post(url, **kwargs):
        class _Resp:
            status_code = 200

            def raise_for_status(self):
                pass

            def json(self):
                return {"result": {}}

        return _Resp()

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: frames_iter)
        m.setattr(
            detect_loop, "Model", lambda wakeword_models: FakeWakeModel((0.9,))
        )
        m.setattr(detect_loop, "SileroVoiceActivityDetector", _AlwaysSpeechVad)
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(dispatch, "dispatch_async", fake_dispatch_async)
        m.setattr(dispatch, "dispatch", lambda *a, **k: None)
        m.setattr(ack, "play_tick", lambda cfg_arg: ticks.append(cfg_arg))
        m.setattr(
            ack,
            "schedule_deferred_ack",
            lambda grace_ms, turn_id="": acks.append(grace_ms),
        )
        detect_loop.run_loop(cfg)

    return dispatched, ticks, acks, consumed["n"]


# spec: wake-word-loop/capture-is-bounded-by-the-hard-cap-when-speech-runs-long
def test_capture_is_bounded_by_hard_cap_when_speech_runs_long(monkeypatch):
    """Speech never falls silent: window 1 stops at exactly CAPTURE_MS of
    live audio after capture opens, the WAV is dispatched anyway (no trailing
    silence was seen), and the tick + deferred ack fire with the dispatch."""
    capture_ms = 800
    cfg = build_cfg(
        capture_ms=capture_ms,
        preroll_ms=80,
        wake_clip_preroll_ms=80,
        vad_tail_ms=300,
        vad_no_speech_ms=1500,
        vad_threshold=0.5,
    )
    cap_frames = (capture_ms * capture.SAMPLE_RATE) // (
        capture.FRAME_SAMPLES * 1000
    )
    # Far more speech than the cap: the user keeps talking.
    n_frames = 1 + cap_frames * 5

    dispatched, ticks, acks, consumed = _drive_run_loop(
        monkeypatch, cfg, n_frames=n_frames
    )

    assert consumed == n_frames  # loop ran to the end of the stream
    assert len(dispatched) == 1, "the capped capture must be dispatched once"
    # Preroll is the single (trigger) frame buffered before capture opened;
    # the live part is exactly the cap, not the remaining speech.
    live_samples = dispatched[0] - capture.FRAME_SAMPLES
    assert live_samples == cap_frames * capture.FRAME_SAMPLES
    assert live_samples * 1000 // capture.SAMPLE_RATE == capture_ms
    assert len(ticks) == 1, "speech-end tick plays on the hard-cap dispatch"
    assert acks == [cfg.ack_grace_ms], "deferred ack is scheduled on the hard cap"


# spec: wake-word-loop/preroll-buffer-cold-start-logs-partial-slice
def test_preroll_cold_start_logs_partial_slice_and_capture_continues(
    monkeypatch, caplog
):
    """The wake fires on the service's first frame (uptime << PREROLL_MS):
    the available preroll (one 80 ms frame) is prepended, wake.preroll_partial
    is logged at DEBUG, and the turn carries on into capture and dispatch."""
    capture_ms = 800
    cfg = build_cfg(
        capture_ms=capture_ms,
        preroll_ms=600,
        vad_tail_ms=300,
        vad_no_speech_ms=1500,
        vad_threshold=0.5,
    )
    cap_frames = (capture_ms * capture.SAMPLE_RATE) // (
        capture.FRAME_SAMPLES * 1000
    )
    assert capture.FRAME_SAMPLES * 1000 // capture.SAMPLE_RATE < cfg.preroll_ms

    with caplog.at_level(logging.DEBUG, logger="radiobox.wakeword"):
        dispatched, _ticks, _acks, _consumed = _drive_run_loop(
            monkeypatch, cfg, n_frames=1 + cap_frames + 3
        )

    partial = [r for r in caplog.records if "wake.preroll_partial" in r.getMessage()]
    assert partial, "expected a wake.preroll_partial diagnostic on cold start"
    assert all(r.levelno == logging.DEBUG for r in partial)
    # Capture continued: the turn dispatched preroll (whatever was available,
    # one frame, shorter than PREROLL_MS) + the live capture.
    assert dispatched == [(1 + cap_frames) * capture.FRAME_SAMPLES]
