"""Tests for VAD-endpointed capture in the wakeword loop."""
from __future__ import annotations

import json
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
from capture import VAD_CHUNK_MS
from vad_capture import SileroVoiceActivityDetector, vad_endpointed_capture

REPO_ROOT = Path(__file__).resolve().parents[2]
RADIO4_WAV = REPO_ROOT / "sounds" / "wake-play-radio4.wav"


def _read_fixture_frames(path: Path) -> list[np.ndarray]:
    with wave.open(str(path), "rb") as wf:
        assert wf.getframerate() == capture.SAMPLE_RATE
        assert wf.getnchannels() == 1
        assert wf.getsampwidth() == 2
        raw = wf.readframes(wf.getnframes())
    samples = np.frombuffer(raw, dtype=np.int16)
    frames: list[np.ndarray] = []
    n = capture.FRAME_SAMPLES
    for off in range(0, samples.size - n + 1, n):
        frames.append(samples[off : off + n].copy())
    return frames


@pytest.fixture
def vad():
    v = SileroVoiceActivityDetector()
    # Warm + reset to mirror run_loop().
    v.process_array(np.zeros(capture.VAD_CHUNK_SAMPLES, dtype=np.float32))
    v.reset()
    return v


def test_vad_endpoints_before_hard_cap_for_real_utterance(vad):
    """The wake-play-radio4 fixture (~3.0 s including silence padding)
    endpoints before the 4 s hard cap."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    fixture_frames = _read_fixture_frames(RADIO4_WAV)
    capture_ms = 4000
    capture_frames = (capture_ms * capture.SAMPLE_RATE) // (
        capture.FRAME_SAMPLES * 1000
    )

    captured, speech_seen, speech_ms, no_speech_bailed, first_speech_ns = (
        vad_endpointed_capture(
            iter(fixture_frames),
            vad,
            max_frames=capture_frames,
            tail_ms=300,
            no_speech_ms=1500,
            threshold=0.5,
        )
    )

    assert speech_seen, "expected VAD to detect speech in the fixture"
    assert first_speech_ns is not None
    assert not no_speech_bailed
    captured_ms = len(captured) * (
        capture.FRAME_SAMPLES * 1000 // capture.SAMPLE_RATE
    )
    # Strictly shorter than the hard cap proves VAD endpointed early.
    # The wake-play-radio4 fixture is ~3.0 s including silence padding;
    # 3.2 s is a generous gate.
    assert captured_ms < 3200, (
        f"captured {captured_ms} ms — VAD did not endpoint before hard cap"
    )


def test_vad_no_speech_bailout_on_silence(vad):
    """All-silence input bails out before the no_speech window if no speech is seen."""
    silence = np.zeros(capture.FRAME_SAMPLES, dtype=np.int16)
    capture_ms = 4000
    capture_frames = (capture_ms * capture.SAMPLE_RATE) // (
        capture.FRAME_SAMPLES * 1000
    )
    silence_frames = [silence.copy() for _ in range(capture_frames)]

    captured, speech_seen, speech_ms, no_speech_bailed, first_speech_ns = (
        vad_endpointed_capture(
            iter(silence_frames),
            vad,
            max_frames=capture_frames,
            tail_ms=300,
            no_speech_ms=1000,
            threshold=0.5,
        )
    )

    assert no_speech_bailed
    assert not speech_seen
    assert speech_ms == 0
    assert first_speech_ns is None, "no chunk crossed threshold — gap must be absent"
    captured_ms = len(captured) * (
        capture.FRAME_SAMPLES * 1000 // capture.SAMPLE_RATE
    )
    # Bailout happens shortly after `no_speech_ms`, not after the full hard cap.
    assert captured_ms < capture_ms, (
        f"captured {captured_ms} ms — should have bailed before hard cap"
    )


def test_vad_min_speech_ms_filters_brief_blip_before_real_speech(vad):
    """A brief noise blip followed by silence then real speech must NOT endpoint early.

    Reproduces the "Hey Jarvis ... [pause for audio duck] ... play Desert
    Island Discs" failure mode where a ~100 ms music-fade blip was crossing
    VAD threshold, then the natural pause looked like end-of-utterance, and
    the real command never made it into the captured WAV.
    """
    sample_rate = capture.SAMPLE_RATE
    chunk_samples = capture.VAD_CHUNK_SAMPLES

    def _tone_chunk(amplitude: float = 0.4, freq: float = 440.0) -> np.ndarray:
        t = np.arange(chunk_samples, dtype=np.float32) / sample_rate
        return (np.sin(2 * np.pi * freq * t) * (amplitude * 32767)).astype(np.int16)

    def _silence_chunk() -> np.ndarray:
        return np.zeros(chunk_samples, dtype=np.int16)

    # 96 ms blip (3 chunks @ 32 ms) — well below the 200 ms min-speech gate.
    blip = [_tone_chunk() for _ in range(3)]
    # 600 ms of silence — natural pause; longer than tail_ms but the gate
    # blocks the silence-tail endpoint while consecutive_speech < min_speech.
    pause = [_silence_chunk() for _ in range(19)]
    # 1.5 s of sustained speech — well above the 200 ms gate.
    command = [_tone_chunk(freq=300.0) for _ in range(46)]
    # Final silence so the tail endpoint fires once command is done.
    trailing = [_silence_chunk() for _ in range(15)]

    # The function consumes one chunk per FRAME, so wrap each chunk in a
    # FRAME_SAMPLES-sized array. VAD_CHUNK_SAMPLES == FRAME_SAMPLES / 2.5
    # (1280/512 actually), so we need to package them carefully.
    frames: list[np.ndarray] = []
    pending = np.empty(0, dtype=np.int16)
    for chunk in blip + pause + command + trailing:
        pending = np.concatenate([pending, chunk]) if pending.size else chunk
        while pending.size >= capture.FRAME_SAMPLES:
            frames.append(pending[: capture.FRAME_SAMPLES].copy())
            pending = pending[capture.FRAME_SAMPLES :]

    captured, speech_seen, speech_ms, no_speech_bailed, first_speech_ns = (
        vad_endpointed_capture(
            iter(frames),
            vad,
            max_frames=len(frames),
            tail_ms=300,
            no_speech_ms=10_000,  # disable the no-speech bail for this test
            threshold=0.5,
            min_speech_ms=200,
        )
    )

    assert speech_seen, "expected VAD to register the sustained command portion"
    assert not no_speech_bailed
    # The captured window must include the full command — i.e. the function
    # did NOT endpoint during the early blip+pause sequence.
    captured_ms = len(captured) * (
        capture.FRAME_SAMPLES * 1000 // capture.SAMPLE_RATE
    )
    blip_plus_pause_ms = (len(blip) + len(pause)) * capture.VAD_CHUNK_MS
    assert captured_ms > blip_plus_pause_ms + 500, (
        f"captured only {captured_ms} ms — VAD endpointed before the real command "
        f"(blip+pause was {blip_plus_pause_ms} ms)"
    )


def test_vad_hard_cap_when_speech_runs_long(vad):
    """If speech never falls silent, capture stops at the hard cap (no early endpoint)."""
    # Synthesise a sustained tone that VAD treats as speech.
    t = np.arange(capture.FRAME_SAMPLES, dtype=np.float32) / capture.SAMPLE_RATE
    tone = (np.sin(2 * np.pi * 440 * t) * 16000).astype(np.int16)
    capture_ms = 800  # short cap for fast test
    capture_frames = (capture_ms * capture.SAMPLE_RATE) // (
        capture.FRAME_SAMPLES * 1000
    )
    frames = [tone.copy() for _ in range(capture_frames)]

    captured, speech_seen, speech_ms, no_speech_bailed, first_speech_ns = (
        vad_endpointed_capture(
            iter(frames),
            vad,
            max_frames=capture_frames,
            tail_ms=300,
            no_speech_ms=1500,
            threshold=0.5,
        )
    )

    assert not no_speech_bailed
    assert len(captured) == capture_frames, (
        "hard-cap path should capture every frame up to max_frames"
    )


def _speech_frames(n_command_chunks: int = 46) -> list[np.ndarray]:
    """Build FRAME_SAMPLES-sized frames carrying a sustained tone VAD reads as speech."""
    chunk_samples = capture.VAD_CHUNK_SAMPLES
    t = np.arange(chunk_samples, dtype=np.float32) / capture.SAMPLE_RATE
    tone = (np.sin(2 * np.pi * 300.0 * t) * (0.4 * 32767)).astype(np.int16)
    silence = np.zeros(chunk_samples, dtype=np.int16)
    chunks = [tone.copy() for _ in range(n_command_chunks)] + [
        silence.copy() for _ in range(15)
    ]
    frames: list[np.ndarray] = []
    pending = np.empty(0, dtype=np.int16)
    for chunk in chunks:
        pending = np.concatenate([pending, chunk]) if pending.size else chunk
        while pending.size >= capture.FRAME_SAMPLES:
            frames.append(pending[: capture.FRAME_SAMPLES].copy())
            pending = pending[capture.FRAME_SAMPLES :]
    return frames


def test_vad_capture_first_speech_ns_stamped_at_first_crossing_and_gap_matches(
    vad, monkeypatch
):
    """first_speech_ns is stamped on the FIRST monotonic_ns() call (the first
    threshold crossing), and the run_loop gap formula yields the known offset.

    An incrementing clock (1 ms/call) is used so that stamping anywhere other
    than the first crossing — or stamping more than once — would change the
    observed value. The flat-sentinel form could not distinguish those.
    """
    frames = _speech_frames()
    BASE_NS = 1_000_000_000
    STEP_NS = 1_000_000  # 1 ms per call

    counter = {"n": 0}

    def fake_clock() -> int:
        v = BASE_NS + counter["n"] * STEP_NS
        counter["n"] += 1
        return v

    monkeypatch.setattr(wakeword.time, "monotonic_ns", fake_clock)

    captured, speech_seen, speech_ms, no_speech_bailed, first_speech_ns = (
        vad_endpointed_capture(
            iter(frames),
            vad,
            max_frames=len(frames),
            tail_ms=300,
            no_speech_ms=10_000,
            threshold=0.5,
        )
    )

    assert speech_seen
    # Stamped on the very first monotonic_ns() call inside the function.
    assert first_speech_ns == BASE_NS
    # Replicate run_loop's gap computation against a wake-detect 5 ms earlier:
    # the formula must yield exactly that known offset.
    wake_detect_ns = BASE_NS - 5 * STEP_NS
    assert (first_speech_ns - wake_detect_ns) // 1_000_000 == 5


def test_run_loop_omits_gap_attr_on_no_speech(monkeypatch, capsys):
    """The wake.capture span omits wake_to_command_gap_ms when no speech is captured."""
    cfg = Config(
        enabled=True,
        input_mode="alsa",
        capture_device="default",
        fixture_path=None,
        model_name="hey_jarvis",
        confidence=0.5,
        capture_ms=4000,
        orchestrator_url="http://127.0.0.1:9999",
        request_timeout_s=30,
        listening_start_timeout_s=0.5,
        vad_tail_ms=300,
        vad_no_speech_ms=200,
        vad_threshold=0.5,
    )

    silence = np.zeros(capture.FRAME_SAMPLES, dtype=np.int16)
    frames_iter = iter([silence.copy() for _ in range(200)])

    class FakeModel:
        def __init__(self):
            self._fired = False

        def predict(self, frame):
            if not self._fired:
                self._fired = True
                return {"hey_jarvis": 0.9}
            return {"hey_jarvis": 0.0}

        def reset(self):
            pass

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
        m.setattr(detect_loop, "Model", lambda wakeword_models: FakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(dispatch, "dispatch_async", lambda *a, **k: None)
        m.setattr(dispatch, "dispatch", lambda *a, **k: None)
        m.setattr(canned, "late_boop_available", lambda: False)
        detect_loop.run_loop(cfg)

    spans = [
        json.loads(line)
        for line in capsys.readouterr().err.splitlines()
        if "radiobox.span/v1" in line
    ]
    capture_spans = [s for s in spans if s["stage"] == "wake.capture"]
    assert capture_spans, "expected a wake.capture span"
    assert "wake_to_command_gap_ms" not in capture_spans[0]["attrs"], (
        "gap attr must be omitted (not 0/-1) when no speech was captured"
    )


def test_run_loop_emits_gap_on_capture_after_boop(monkeypatch, capsys):
    """The wake.capture_after_boop span carries wake_to_command_gap_ms.

    vad_endpointed_capture is stubbed so the first window no-speech-bails (boop
    fires) and the second window returns speech — deterministic regardless of
    how the local VAD classifies synthetic audio.
    """
    cfg = Config(
        enabled=True,
        input_mode="alsa",
        capture_device="default",
        fixture_path=None,
        model_name="hey_jarvis",
        confidence=0.5,
        capture_ms=4000,
        orchestrator_url="http://127.0.0.1:9999",
        request_timeout_s=30,
        listening_start_timeout_s=0.5,
        vad_tail_ms=300,
        vad_no_speech_ms=200,
        vad_threshold=0.5,
    )

    silence = np.zeros(capture.FRAME_SAMPLES, dtype=np.int16)
    frames_iter = iter([silence.copy() for _ in range(200)])

    class FakeModel:
        def __init__(self):
            self._fired = False

        def predict(self, frame):
            if not self._fired:
                self._fired = True
                return {"hey_jarvis": 0.9}
            return {"hey_jarvis": 0.0}

        def reset(self):
            pass

    def fake_post(url, **kwargs):
        class _Resp:
            status_code = 200

            def raise_for_status(self):
                pass

            def json(self):
                return {"result": {}}

        return _Resp()

    calls = {"n": 0}

    def fake_vad(frames_arg, vad_arg, **kwargs):
        calls["n"] += 1
        if calls["n"] == 1:
            # First window: no speech → bail (triggers the late-boop path).
            return ([], False, 0, True, None)
        # Second window: speech captured, gap stamped at a real monotonic time.
        return ([silence.copy()], True, 500, False, wakeword.time.monotonic_ns())

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: frames_iter)
        m.setattr(detect_loop, "Model", lambda wakeword_models: FakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(vad_capture, "vad_endpointed_capture", fake_vad)
        m.setattr(canned, "late_boop_available", lambda: True)
        m.setattr(canned, "play_late_boop", lambda: None)
        m.setattr(wakeword.time, "sleep", lambda _s: None)
        m.setattr(dispatch, "dispatch_async", lambda *a, **k: None)
        m.setattr(dispatch, "dispatch", lambda *a, **k: None)
        m.setattr(ack, "schedule_deferred_ack", lambda *a, **k: None)
        detect_loop.run_loop(cfg)

    spans = [
        json.loads(line)
        for line in capsys.readouterr().err.splitlines()
        if "radiobox.span/v1" in line
    ]
    boop_spans = [s for s in spans if s["stage"] == "wake.capture_after_boop"]
    assert boop_spans, "expected a wake.capture_after_boop span"
    gap = boop_spans[0]["attrs"].get("wake_to_command_gap_ms")
    assert gap is not None, "after-boop span must carry the gap when speech is captured"
    assert isinstance(gap, int) and gap >= 0


def test_run_loop_emits_no_speech_diagnostic(monkeypatch, caplog, tmp_path):
    """run_loop logs `wake.no_speech` when VAD bails out and does not dispatch."""
    cfg = Config(
        enabled=True,
        input_mode="alsa",
        capture_device="default",
        fixture_path=None,
        model_name="hey_jarvis",
        confidence=0.5,
        capture_ms=4000,
        orchestrator_url="http://127.0.0.1:9999",
        request_timeout_s=30,
        listening_start_timeout_s=0.5,
        vad_tail_ms=300,
        vad_no_speech_ms=200,  # bail very fast for this test
        vad_threshold=0.5,
    )

    silence = np.zeros(capture.FRAME_SAMPLES, dtype=np.int16)
    # Provide a single trigger frame and a stream of silence; once detection fires,
    # the VAD loop sees only silence and bails out, then raises StopIteration to exit.
    frames_data = [silence.copy() for _ in range(200)]
    frames_iter = iter(frames_data)

    class FakeModel:
        def __init__(self):
            self._fired = False

        def predict(self, frame):
            if not self._fired:
                self._fired = True
                return {"hey_jarvis": 0.9}
            return {"hey_jarvis": 0.0}

        def reset(self):
            pass

    dispatch_calls: list = []

    def fake_dispatch_async(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0):
        dispatch_calls.append((len(wav_bytes), confidence))

    def fake_dispatch(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0):
        dispatch_calls.append((len(wav_bytes), confidence))

    def fake_post(url, **kwargs):
        class _Resp:
            status_code = 200

            def raise_for_status(self):
                pass

        return _Resp()

    tick_calls: list = []
    schedule_calls: list[int] = []

    def fake_play_tick(cfg_arg):
        tick_calls.append(cfg_arg)

    def fake_schedule(grace_ms, turn_id=""):
        schedule_calls.append(grace_ms)

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: frames_iter)
        m.setattr(detect_loop, "Model", lambda wakeword_models: FakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(ack, "play_tick", fake_play_tick)
        m.setattr(ack, "schedule_deferred_ack", fake_schedule)
        m.setattr(dispatch, "dispatch_async", fake_dispatch_async)
        m.setattr(dispatch, "dispatch", fake_dispatch)

        with caplog.at_level(logging.INFO, logger="radiobox.wakeword"):
            detect_loop.run_loop(cfg)

    assert dispatch_calls == [], "should not POST /listen on no-speech bailout"
    assert tick_calls == [], "tick must not play on no-speech bail-out"
    assert schedule_calls == [], "deferred ack must not be scheduled on no-speech bail-out"
    assert any("wake.no_speech" in rec.message for rec in caplog.records), (
        f"expected wake.no_speech diagnostic, got: "
        f"{[r.message for r in caplog.records]}"
    )
