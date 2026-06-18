"""Tests for the dispatch sequence in run_loop.

Per `defer-speech-ack-with-tick`: speech-detected fires the speech-end tick
AND schedules the deferred ack (in parallel with /listen dispatch); no-speech
bail fires neither cue.
"""
import logging
import wave
from pathlib import Path

import numpy as np
import pytest

import wakeword
from wakeword import Config

REPO_ROOT = Path(__file__).resolve().parents[2]
RADIO4_WAV = REPO_ROOT / "sounds" / "wake-play-radio4.wav"


def _fixture_cfg(fixture_path: Path, *, capture_ms: int = 4000) -> Config:
    return Config(
        enabled=True,
        input_mode="fixture",
        capture_device="default",
        fixture_path=fixture_path,
        model_name="hey_jarvis",
        confidence=0.5,  # _OneShotWakeModel returns 0.99 once, then 0.0
        capture_ms=capture_ms,
        orchestrator_url="http://127.0.0.1:9999",
        request_timeout_s=30,
        listening_start_timeout_s=0.5,
        vad_no_speech_ms=200,
    )


def _write_silence_wav(path: Path, duration_ms: int) -> None:
    samples = np.zeros(
        wakeword.SAMPLE_RATE * duration_ms // 1000, dtype=np.int16
    )
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(wakeword.SAMPLE_RATE)
        wf.writeframes(samples.tobytes())


class _OneShotWakeModel:
    """Fires on the first frame, then stays silent."""

    def __init__(self):
        self._fired = False

    def predict(self, frame):
        if not self._fired:
            self._fired = True
            return {"hey_jarvis": 0.99}
        return {"hey_jarvis": 0.0}

    def reset(self):
        pass


def test_tick_and_deferred_ack_fire_on_speech_detected(monkeypatch):
    """Speech fixture → wake fires → VAD sees speech → tick AND deferred-ack
    scheduling both run in parallel with dispatch."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = _fixture_cfg(RADIO4_WAV)
    tick_calls: list = []
    schedule_calls: list[int] = []
    dispatch_calls: list[tuple[int, float]] = []

    def fake_play_tick(cfg_arg):
        tick_calls.append(cfg_arg)

    def fake_schedule(grace_ms, turn_id=""):
        schedule_calls.append((grace_ms, turn_id))

    def fake_dispatch(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0):
        dispatch_calls.append((len(wav_bytes), confidence))

    with monkeypatch.context() as m:
        m.setattr(wakeword, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(wakeword, "play_tick", fake_play_tick)
        m.setattr(wakeword, "schedule_deferred_ack", fake_schedule)
        m.setattr(wakeword, "dispatch", fake_dispatch)
        wakeword.run_loop(cfg)

    assert len(tick_calls) == 1, (
        f"expected exactly one tick on speech-detected, got {len(tick_calls)}"
    )
    assert len(schedule_calls) == 1, (
        f"expected exactly one deferred-ack schedule, got {schedule_calls}"
    )
    grace_ms_called, turn_id_called = schedule_calls[0]
    assert grace_ms_called == cfg.ack_grace_ms, (
        f"expected grace_ms={cfg.ack_grace_ms}, got {grace_ms_called}"
    )
    assert turn_id_called, "schedule_deferred_ack must receive a non-empty turn_id for correlation"
    assert len(dispatch_calls) == 1, (
        f"expected exactly one dispatch on speech-detected, got {len(dispatch_calls)}"
    )


def test_dispatch_forwards_epoch_field(monkeypatch):
    """The /listen POST carries the per-turn epoch as an additive multipart
    field when stamped, and omits it entirely when unstamped (epoch 0)."""
    cfg = _fixture_cfg(Path("/tmp/unused.wav"))
    captured: dict = {}

    class _FakeResp:
        status_code = 200
        text = ""

        def json(self):
            return {"ok": True, "result": {}}

    def fake_post(url, files=None, headers=None, timeout=None):
        captured["files"] = files
        return _FakeResp()

    monkeypatch.setattr(wakeword.requests, "post", fake_post)

    wakeword.dispatch(cfg, b"RIFFwav", confidence=0.9, epoch=3)
    assert ("epoch", (None, "3")) in captured["files"], "stamped epoch must ride /listen"

    captured.clear()
    wakeword.dispatch(cfg, b"RIFFwav", confidence=0.9, epoch=0)
    assert not any(f[0] == "epoch" for f in captured["files"]), (
        "unstamped (epoch 0) must omit the field — byte-identical to old contract"
    )


def test_neither_tick_nor_ack_on_no_speech_bail(monkeypatch, tmp_path):
    """Silence-only fixture → wake fires → VAD bails on no speech → no tick,
    no deferred-ack scheduling, no dispatch."""
    silence_wav = tmp_path / "silence.wav"
    _write_silence_wav(silence_wav, duration_ms=2000)
    cfg = _fixture_cfg(silence_wav)

    tick_calls: list = []
    schedule_calls: list[int] = []
    dispatch_calls: list = []

    def fake_play_tick(cfg_arg):
        tick_calls.append(cfg_arg)

    def fake_schedule(grace_ms, turn_id=""):
        schedule_calls.append(grace_ms)

    def fake_dispatch(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0):
        dispatch_calls.append(len(wav_bytes))

    with monkeypatch.context() as m:
        m.setattr(wakeword, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(wakeword, "play_tick", fake_play_tick)
        m.setattr(wakeword, "schedule_deferred_ack", fake_schedule)
        m.setattr(wakeword, "dispatch", fake_dispatch)
        wakeword.run_loop(cfg)

    assert tick_calls == [], "tick must not play on no-speech bail-out"
    assert schedule_calls == [], "deferred ack must not be scheduled on no-speech bail-out"
    assert dispatch_calls == [], "dispatch must not run on no-speech bail-out"


def test_listening_start_http_error_logs_warning_and_still_proceeds(monkeypatch, caplog):
    """A non-2xx /listening/start response is logged and the capture loop proceeds."""
    cfg = Config(
        enabled=True,
        input_mode="alsa",
        capture_device="default",
        fixture_path=None,
        model_name="hey_jarvis",
        confidence=0.5,
        capture_ms=80,
        orchestrator_url="http://127.0.0.1:9999",
        request_timeout_s=30,
        listening_start_timeout_s=0.5,
        vad_no_speech_ms=200,
    )

    frames = iter([
        np.zeros(wakeword.FRAME_SAMPLES, dtype=np.int16),
        np.zeros(wakeword.FRAME_SAMPLES, dtype=np.int16),
    ])
    events: list = []

    class FakeModel:
        def predict(self, frame):
            return {"hey_jarvis": 0.9}

        def reset(self):
            events.append("reset")

    class FakeResponse:
        status_code = 404
        text = "not found"

        def raise_for_status(self):
            raise wakeword.requests.HTTPError("404 Client Error: Not Found")

    def fake_post(url, **kwargs):
        events.append(("post", url, kwargs.get("timeout")))
        return FakeResponse()

    def fake_play_tick(cfg_arg):
        events.append(("tick",))

    def fake_schedule(grace_ms, turn_id=""):
        events.append(("schedule", grace_ms))

    def fake_dispatch_async(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0):
        events.append(("dispatch_async", len(wav_bytes), confidence))

    with monkeypatch.context() as m:
        m.setattr(wakeword, "alsa_frames", lambda device, **kwargs: frames)
        m.setattr(wakeword, "Model", lambda wakeword_models: FakeModel())
        m.setattr(wakeword.requests, "post", fake_post)
        m.setattr(wakeword, "play_tick", fake_play_tick)
        m.setattr(wakeword, "schedule_deferred_ack", fake_schedule)
        m.setattr(wakeword, "dispatch_async", fake_dispatch_async)

        with caplog.at_level(logging.WARNING):
            wakeword.run_loop(cfg)

    assert "listening/start failed; proceeding without pause" in caplog.text
    assert events[0] == ("post", "http://127.0.0.1:9999/listening/start", 0.5)
    # Silence input → VAD bails → no tick, no schedule, no dispatch.
    assert ("tick",) not in events
    assert not any(isinstance(e, tuple) and e[0] == "schedule" for e in events)
    assert all(e[0] != "dispatch_async" for e in events if isinstance(e, tuple))
