"""Tests for VAD-endpointed capture in the wakeword loop."""
from __future__ import annotations

import logging
import wave
from pathlib import Path

import numpy as np
import pytest

import wakeword
from wakeword import (
    Config,
    SileroVoiceActivityDetector,
    VAD_CHUNK_MS,
    vad_endpointed_capture,
)

REPO_ROOT = Path(__file__).resolve().parents[2]
RADIO4_WAV = REPO_ROOT / "sounds" / "wake-play-radio4.wav"


def _read_fixture_frames(path: Path) -> list[np.ndarray]:
    with wave.open(str(path), "rb") as wf:
        assert wf.getframerate() == wakeword.SAMPLE_RATE
        assert wf.getnchannels() == 1
        assert wf.getsampwidth() == 2
        raw = wf.readframes(wf.getnframes())
    samples = np.frombuffer(raw, dtype=np.int16)
    frames: list[np.ndarray] = []
    n = wakeword.FRAME_SAMPLES
    for off in range(0, samples.size - n + 1, n):
        frames.append(samples[off : off + n].copy())
    return frames


@pytest.fixture
def vad():
    v = SileroVoiceActivityDetector()
    # Warm + reset to mirror run_loop().
    v.process_array(np.zeros(wakeword.VAD_CHUNK_SAMPLES, dtype=np.float32))
    v.reset()
    return v


def test_vad_endpoints_before_hard_cap_for_real_utterance(vad):
    """The wake-play-radio4 fixture (~3.0 s including silence padding)
    endpoints before the 4 s hard cap."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    fixture_frames = _read_fixture_frames(RADIO4_WAV)
    capture_ms = 4000
    capture_frames = (capture_ms * wakeword.SAMPLE_RATE) // (
        wakeword.FRAME_SAMPLES * 1000
    )

    captured, speech_seen, speech_ms, no_speech_bailed = vad_endpointed_capture(
        iter(fixture_frames),
        vad,
        max_frames=capture_frames,
        tail_ms=300,
        no_speech_ms=1500,
        threshold=0.5,
    )

    assert speech_seen, "expected VAD to detect speech in the fixture"
    assert not no_speech_bailed
    captured_ms = len(captured) * (
        wakeword.FRAME_SAMPLES * 1000 // wakeword.SAMPLE_RATE
    )
    # Strictly shorter than the hard cap proves VAD endpointed early.
    # The wake-play-radio4 fixture is ~3.0 s including silence padding;
    # 3.2 s is a generous gate.
    assert captured_ms < 3200, (
        f"captured {captured_ms} ms — VAD did not endpoint before hard cap"
    )


def test_vad_no_speech_bailout_on_silence(vad):
    """All-silence input bails out before the no_speech window if no speech is seen."""
    silence = np.zeros(wakeword.FRAME_SAMPLES, dtype=np.int16)
    capture_ms = 4000
    capture_frames = (capture_ms * wakeword.SAMPLE_RATE) // (
        wakeword.FRAME_SAMPLES * 1000
    )
    silence_frames = [silence.copy() for _ in range(capture_frames)]

    captured, speech_seen, speech_ms, no_speech_bailed = vad_endpointed_capture(
        iter(silence_frames),
        vad,
        max_frames=capture_frames,
        tail_ms=300,
        no_speech_ms=1000,
        threshold=0.5,
    )

    assert no_speech_bailed
    assert not speech_seen
    assert speech_ms == 0
    captured_ms = len(captured) * (
        wakeword.FRAME_SAMPLES * 1000 // wakeword.SAMPLE_RATE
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
    sample_rate = wakeword.SAMPLE_RATE
    chunk_samples = wakeword.VAD_CHUNK_SAMPLES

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
        while pending.size >= wakeword.FRAME_SAMPLES:
            frames.append(pending[: wakeword.FRAME_SAMPLES].copy())
            pending = pending[wakeword.FRAME_SAMPLES :]

    captured, speech_seen, speech_ms, no_speech_bailed = vad_endpointed_capture(
        iter(frames),
        vad,
        max_frames=len(frames),
        tail_ms=300,
        no_speech_ms=10_000,  # disable the no-speech bail for this test
        threshold=0.5,
        min_speech_ms=200,
    )

    assert speech_seen, "expected VAD to register the sustained command portion"
    assert not no_speech_bailed
    # The captured window must include the full command — i.e. the function
    # did NOT endpoint during the early blip+pause sequence.
    captured_ms = len(captured) * (
        wakeword.FRAME_SAMPLES * 1000 // wakeword.SAMPLE_RATE
    )
    blip_plus_pause_ms = (len(blip) + len(pause)) * wakeword.VAD_CHUNK_MS
    assert captured_ms > blip_plus_pause_ms + 500, (
        f"captured only {captured_ms} ms — VAD endpointed before the real command "
        f"(blip+pause was {blip_plus_pause_ms} ms)"
    )


def test_vad_hard_cap_when_speech_runs_long(vad):
    """If speech never falls silent, capture stops at the hard cap (no early endpoint)."""
    # Synthesise a sustained tone that VAD treats as speech.
    t = np.arange(wakeword.FRAME_SAMPLES, dtype=np.float32) / wakeword.SAMPLE_RATE
    tone = (np.sin(2 * np.pi * 440 * t) * 16000).astype(np.int16)
    capture_ms = 800  # short cap for fast test
    capture_frames = (capture_ms * wakeword.SAMPLE_RATE) // (
        wakeword.FRAME_SAMPLES * 1000
    )
    frames = [tone.copy() for _ in range(capture_frames)]

    captured, speech_seen, speech_ms, no_speech_bailed = vad_endpointed_capture(
        iter(frames),
        vad,
        max_frames=capture_frames,
        tail_ms=300,
        no_speech_ms=1500,
        threshold=0.5,
    )

    assert not no_speech_bailed
    assert len(captured) == capture_frames, (
        "hard-cap path should capture every frame up to max_frames"
    )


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

    silence = np.zeros(wakeword.FRAME_SAMPLES, dtype=np.int16)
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

    def fake_dispatch_async(cfg_arg, wav_bytes, *, confidence, turn_id=""):
        dispatch_calls.append((len(wav_bytes), confidence))

    def fake_dispatch(cfg_arg, wav_bytes, *, confidence, turn_id=""):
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
        m.setattr(wakeword, "alsa_frames", lambda device, **kwargs: frames_iter)
        m.setattr(wakeword, "Model", lambda wakeword_models: FakeModel())
        m.setattr(wakeword.requests, "post", fake_post)
        m.setattr(wakeword, "play_tick", fake_play_tick)
        m.setattr(wakeword, "schedule_deferred_ack", fake_schedule)
        m.setattr(wakeword, "dispatch_async", fake_dispatch_async)
        m.setattr(wakeword, "dispatch", fake_dispatch)

        with caplog.at_level(logging.INFO, logger="radiobox.wakeword"):
            wakeword.run_loop(cfg)

    assert dispatch_calls == [], "should not POST /listen on no-speech bailout"
    assert tick_calls == [], "tick must not play on no-speech bail-out"
    assert schedule_calls == [], "deferred ack must not be scheduled on no-speech bail-out"
    assert any("wake.no_speech" in rec.message for rec in caplog.records), (
        f"expected wake.no_speech diagnostic, got: "
        f"{[r.message for r in caplog.records]}"
    )
