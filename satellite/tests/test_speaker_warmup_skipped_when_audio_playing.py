"""Speaker warm-up is stopped at once when audio was already playing.

When `/listening/start` reports that content was already playing (`paused`
for BBC/Spotify, `chime_ducked` for a chime) the amplifier's input gate is
already open, so the wake path stops the warm-up it started at wake detection
straight away, and the duck/pause turn carries on to `/listen` dispatch
without waiting on the warm-up.
"""
from __future__ import annotations

from pathlib import Path

import pytest

import capture
import detect_loop
import dispatch
import warmup
from tests.conftest import build_cfg

REPO_ROOT = Path(__file__).resolve().parents[2]
RADIO4_WAV = REPO_ROOT / "sounds" / "wake-play-radio4.wav"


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


class _Resp:
    status_code = 200
    text = ""

    def __init__(self, result):
        self._result = result

    def raise_for_status(self):
        pass

    def json(self):
        return {"ok": True, "result": self._result}


# spec: speaker-warmup/warm-up-skipped-while-audio-is-already-playing
@pytest.mark.parametrize("field", ["paused", "chime_ducked"])
def test_warmup_stopped_on_already_playing_and_turn_dispatches(monkeypatch, field):
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    events: list[str] = []
    monkeypatch.setattr(warmup, "start_warmup", lambda cfg: events.append("warmup.start"))
    monkeypatch.setattr(warmup, "stop_warmup", lambda: events.append("warmup.stop") or True)

    def _post(url, **kwargs):
        if url.endswith("/listening/start"):
            events.append("listening.start")
            return _Resp({field: True, "epoch": 7, "listen_token": 1})
        events.append(f"post:{url.rsplit('/', 1)[-1]}")
        return _Resp({})

    monkeypatch.setattr(dispatch.requests, "post", _post)
    monkeypatch.setattr(
        dispatch, "dispatch",
        lambda cfg, wav, *, confidence, turn_id="", epoch=0: events.append(f"dispatch:{epoch}"),
    )
    monkeypatch.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
    # Speech from the fixture WAV fed through the live (alsa) path, so the
    # turn runs `/listening/start` and the duck/pause branch.
    monkeypatch.setattr(
        capture, "alsa_frames", lambda device, **k: capture.fixture_frames(RADIO4_WAV)
    )

    detect_loop.run_loop(build_cfg(input_mode="alsa", warmup_enabled=True))

    assert events.count("warmup.stop") == 1, f"warm-up stopped once; got {events}"
    i_start = events.index("warmup.start")
    i_listening = events.index("listening.start")
    i_stop = events.index("warmup.stop")
    # Stopped as soon as /listening/start reports audio already playing:
    # right after that response, before capture and dispatch.
    assert i_start < i_listening < i_stop == i_listening + 1, events
    # The duck/pause turn proceeds unchanged to /listen dispatch, carrying
    # the epoch /listening/start handed out.
    assert "dispatch:7" in events, f"turn must still dispatch; got {events}"
    assert i_stop < events.index("dispatch:7")
