"""wakeword-packaging: no earcon plays on wake detection.

Drives the real `detect_loop.run_loop` in alsa mode with a one-shot wake
model and silent frames, for each way `/listening/start` can resolve
(acknowledged, `paused:false`, timed out, errored). Every audible sink a cue
can reach is spied in one ordered event log beside the `/listening/start`
POST and each VAD capture window, so the test sees what played between the
POST resolving and capture opening, and which file the only boop came from.
"""
from __future__ import annotations

import threading
import time
from pathlib import Path

import numpy as np
import pytest
import requests

import audio_playback
import canned
import capture
import chime
import detect_loop
import dispatch
import vad_capture
import wakeword
from tests.conftest import build_cfg

CANNED_SRC = Path(__file__).resolve().parents[2] / "sounds" / "canned"


class _OneShotWakeModel:
    """Fires above threshold on the first frame, then stays silent."""

    def __init__(self):
        self._fired = False

    def predict(self, frame):
        if not self._fired:
            self._fired = True
            return {"hey_jarvis": 0.99}
        return {"hey_jarvis": 0.0}

    def reset(self):
        pass


class _Response:
    def __init__(self, result):
        self._result = result

    def raise_for_status(self):
        return None

    def json(self):
        return {"result": self._result}


def _silence(n: int) -> list[np.ndarray]:
    return [np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(n)]


def _ack(result):
    return lambda: _Response(result)


def _raise(err):
    def go():
        raise err

    return go


OUTCOMES = {
    "acknowledged": _ack({"paused": True, "listen_token": 7}),
    "paused_false": _ack({"paused": False, "listen_token": 7}),
    "timed_out": _raise(requests.Timeout("listening/start timed out")),
    "errored": _raise(requests.ConnectionError("orchestrator down")),
}


# spec: wakeword-packaging/no-earcon-plays-on-wake-detection
@pytest.mark.parametrize("outcome", sorted(OUTCOMES))
def test_wake_opens_capture_with_no_cue_and_only_late_boop_plays(
    monkeypatch, outcome
):
    cfg = build_cfg(capture_ms=1000, vad_no_speech_ms=200)
    events: list = []
    lock = threading.Lock()

    def record(event):
        with lock:
            events.append(event)

    def fake_post(url, **kwargs):
        if url.endswith("/listening/start"):
            record("listening_start_sent")
            try:
                return OUTCOMES[outcome]()
            finally:
                record("listening_start_resolved")
        record(("post", url))
        return _Response({})

    real_capture = vad_capture.vad_endpointed_capture

    def spy_capture(*args, **kwargs):
        record("capture_open")
        try:
            return real_capture(*args, **kwargs)
        finally:
            record("capture_closed")

    def spy_play(path, *args, **kwargs):
        record(("play", Path(path)))

    sections, by_id = canned._load_manifest_views(CANNED_SRC)
    assert "boop" in [p.stem for p in sections["cues"]]

    with monkeypatch.context() as m:
        # The real manifest's [cues] section decides what `boop` resolves to.
        m.setattr(canned, "_CANNED_BY_ID", by_id)
        m.setattr(audio_playback, "_play_wav_blocking", spy_play)
        m.setattr(canned, "_play_cue_scaled_blocking", spy_play)
        m.setattr(chime, "_play_chime_via_sounddevice", spy_play)
        m.setattr(chime, "_play_chime_via_aplay", spy_play)
        m.setattr(audio_playback.sd, "play", lambda *a, **k: record(("play", "sd")))
        m.setattr(vad_capture, "vad_endpointed_capture", spy_capture)
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: iter(_silence(80)))
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(dispatch, "dispatch_async", lambda *a, **k: record("dispatch"))
        m.setattr(wakeword.time, "sleep", lambda _s: None)
        detect_loop.run_loop(cfg)

        # Cues play on daemon threads: wait (bounded) for the boop to land.
        deadline = time.monotonic() + 10
        boop = CANNED_SRC / "boop.wav"
        while time.monotonic() < deadline:
            with lock:
                if ("play", boop) in events:
                    break
            time.sleep(0.01)

    with lock:
        log = list(events)

    resolved = log.index("listening_start_resolved")
    first_open = log.index("capture_open")
    # Capture opens straight after /listening/start resolves: nothing at all,
    # let alone a cue, happens in between.
    assert first_open == resolved + 1, log
    assert not any(isinstance(e, tuple) and e[0] == "play" for e in log[:first_open]), log

    # The only boop is the late boop, the manifest's boop.wav, played after
    # window 1 bailed with no speech (and before the after-boop window).
    plays = [e[1] for e in log if isinstance(e, tuple) and e[0] == "play"]
    boop_plays = [p for p in plays if p == boop]
    assert len(boop_plays) == 1, log
    boop_at = log.index(("play", boop))
    first_close = log.index("capture_closed")
    assert first_close < boop_at, log
    assert "dispatch" not in log, log
