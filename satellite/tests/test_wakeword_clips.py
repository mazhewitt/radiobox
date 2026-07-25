"""run_loop → wake_clips integration: every wake detection spools a clip.

The clip (preroll + first capture window) must be saved on BOTH turn shapes:
speech-detected AND no-speech bail — the no-speech bails are exactly the
false-wake corpus the clips exist to collect.
"""
import wave
from pathlib import Path

import numpy as np
import pytest

import config
import capture
import ack
import dispatch
import detect_loop
import wakeword
from config import Config

REPO_ROOT = Path(__file__).resolve().parents[2]
RADIO4_WAV = REPO_ROOT / "sounds" / "wake-play-radio4.wav"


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


def _write_silence_wav(path: Path, duration_ms: int) -> None:
    samples = np.zeros(
        capture.SAMPLE_RATE * duration_ms // 1000, dtype=np.int16
    )
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(capture.SAMPLE_RATE)
        wf.writeframes(samples.tobytes())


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


def _run(cfg, monkeypatch, clips_dir: Path):
    monkeypatch.setenv("RADIOBOX_WAKE_CLIPS_DIR", str(clips_dir))
    monkeypatch.delenv("RADIOBOX_WAKE_CLIPS_URL", raising=False)
    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(ack, "play_tick", lambda cfg_arg: None)
        m.setattr(ack, "schedule_deferred_ack", lambda g, turn_id="": None)
        m.setattr(
            dispatch,
            "dispatch",
            lambda cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0: None,
        )
        detect_loop.run_loop(cfg)


def test_clip_saved_on_speech_turn(monkeypatch, tmp_path):
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")
    clips_dir = tmp_path / "clips"
    _run(_fixture_cfg(RADIO4_WAV), monkeypatch, clips_dir)
    clips = list(clips_dir.glob("*.wav"))
    assert len(clips) == 1, f"expected one spooled clip, got {clips}"
    assert "c0.99" in clips[0].name


def test_clip_saved_on_no_speech_bail(monkeypatch, tmp_path):
    silence_wav = tmp_path / "silence.wav"
    _write_silence_wav(silence_wav, duration_ms=2000)
    clips_dir = tmp_path / "clips"
    _run(_fixture_cfg(silence_wav), monkeypatch, clips_dir)
    clips = list(clips_dir.glob("*.wav"))
    assert len(clips) == 1, (
        f"no-speech bails are the false-wake corpus and MUST spool a clip, got {clips}"
    )


def test_no_clips_dir_means_disabled(monkeypatch, tmp_path):
    silence_wav = tmp_path / "silence.wav"
    _write_silence_wav(silence_wav, duration_ms=2000)
    monkeypatch.delenv("RADIOBOX_WAKE_CLIPS_DIR", raising=False)
    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(
            dispatch,
            "dispatch",
            lambda cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0: None,
        )
        detect_loop.run_loop(_fixture_cfg(silence_wav))
    # nothing to assert beyond "did not crash": disabled is the default
