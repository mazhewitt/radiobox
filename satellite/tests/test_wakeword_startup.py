"""Service start-up through the real entry point (wakeword.main): with
RADIOBOX_WAKE_ENABLED=true the configured model and capture device (from the
container env) reach OpenWakeWord and the ALSA stream, and the detect loop
survives a transient capture fault (stall -> reopen)."""
import threading

import numpy as np
import pytest

import capture
import detect_loop
import http_server
import wake_clips
import wake_verifier
import wakeword

FRAME_SAMPLES = capture.FRAME_SAMPLES


class _Done(BaseException):
    """Ends the loop; BaseException so main()'s `except Exception` (which
    turns a fatal loop error into exit code 1) does not swallow it."""


class _CountingModel:
    """Scores 0.0 on every frame; raises _Done after `stop_after` frames."""

    def __init__(self, stop_after):
        self.frames = 0
        self._stop_after = stop_after

    def predict(self, frame):
        self.frames += 1
        if self.frames >= self._stop_after:
            raise _Done
        return {"hey_jarvis": 0.0}

    def reset(self):
        pass


# spec: wake-word-loop/service-starts-and-remains-in-listening-state
def test_startup_uses_configured_model_and_device_and_survives_capture_stall(
    monkeypatch,
):
    monkeypatch.setattr(capture, "READ_TIMEOUT_S", 0.05)
    monkeypatch.setattr(capture, "REOPEN_BACKOFF_INITIAL_S", 0.0)
    monkeypatch.setattr(capture, "REOPEN_BACKOFF_MAX_S", 0.0)

    model = _CountingModel(stop_after=5)
    model_kwargs = []
    opens = []

    def make_model(**kw):
        model_kwargs.append(kw)
        return model

    class StallingStream:
        """Delivers two frames per open, then wedges (a transient fault)."""

        def __init__(self, **kwargs):
            self._cb = kwargs["callback"]
            opens.append(kwargs)

        def __enter__(self):
            cb = self._cb

            def _feed():
                for _ in range(2):
                    cb(np.zeros((FRAME_SAMPLES, 1), dtype=np.int16),
                       FRAME_SAMPLES, None, None)

            threading.Thread(target=_feed, daemon=True).start()
            return self

        def __exit__(self, *a):
            return False

    # WHEN: the container is started with RADIOBOX_WAKE_ENABLED=true and a
    # valid capture device (the env the Quadlet unit hands the process).
    monkeypatch.setenv("RADIOBOX_WAKE_ENABLED", "true")
    monkeypatch.setenv("RADIOBOX_WAKE_INPUT", "alsa")
    monkeypatch.setenv("RADIOBOX_WAKE_CAPTURE_DEVICE", "hw:CARD=XVF3800,DEV=0")
    monkeypatch.setenv("RADIOBOX_WAKE_MODEL", "custom_wake_model")
    monkeypatch.setenv("RADIOBOX_ORCHESTRATOR_URL", "http://orchestrator.invalid:1")

    def _idled():
        raise AssertionError("enabled service idled instead of listening")

    monkeypatch.setattr(wakeword, "idle_forever", _idled)
    monkeypatch.setattr(http_server, "run_health_server", lambda cfg: None)
    monkeypatch.setattr(detect_loop, "Model", make_model)
    monkeypatch.setattr(wake_clips, "from_env", lambda: None)
    monkeypatch.setattr(wake_verifier, "load", lambda p: None)
    monkeypatch.setattr("sounddevice.InputStream", StallingStream)

    with pytest.raises(_Done):
        wakeword.main()

    # initialises OpenWakeWord with the configured model
    assert model_kwargs and model_kwargs[0]["wakeword_models"] == ["custom_wake_model"]
    # opens the configured capture device for read
    assert opens[0]["device"] == "hw:CARD=XVF3800,DEV=0"
    # does not exit on a transient fault: stream was reopened and the loop
    # kept consuming frames (5 > the 2 frames a single open delivers)
    assert len(opens) >= 2
    assert model.frames == 5
