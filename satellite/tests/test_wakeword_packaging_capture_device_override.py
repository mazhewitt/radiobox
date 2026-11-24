"""wakeword-packaging: an operator-set RADIOBOX_WAKE_CAPTURE_DEVICE is the
device the service opens (never the baked `default`) and is the device its
startup log line names."""
import logging

import pytest

import detect_loop
import http_server
import wake_clips
import wake_verifier
import wakeword

OVERRIDE = "hw:CARD=Override,DEV=3"


class _Opened(BaseException):
    """Ends main() at the first stream open; BaseException so main()'s
    `except Exception` does not turn it into exit code 1."""


class _Model:
    def predict(self, frame):
        return {"hey_jarvis": 0.0}

    def reset(self):
        pass


# spec: wakeword-packaging/capture-device-override-always-wins-over-the-baked-default
def test_capture_device_override_is_opened_and_logged_at_startup(
    monkeypatch, caplog
):
    opened_devices = []

    class RecordingStream:
        def __init__(self, **kwargs):
            opened_devices.append(kwargs.get("device"))
            raise _Opened

    # WHEN: the operator sets the capture device to something other than
    # the baked `default`.
    monkeypatch.setenv("RADIOBOX_WAKE_ENABLED", "true")
    monkeypatch.setenv("RADIOBOX_WAKE_INPUT", "alsa")
    monkeypatch.setenv("RADIOBOX_WAKE_CAPTURE_DEVICE", OVERRIDE)
    monkeypatch.setenv("RADIOBOX_ORCHESTRATOR_URL", "http://orchestrator.invalid:1")

    monkeypatch.setattr(wakeword, "idle_forever", lambda: None)
    monkeypatch.setattr(http_server, "run_health_server", lambda cfg: None)
    monkeypatch.setattr(detect_loop, "Model", lambda **kw: _Model())
    monkeypatch.setattr(wake_clips, "from_env", lambda: None)
    monkeypatch.setattr(wake_verifier, "load", lambda p: None)
    monkeypatch.setattr("sounddevice.InputStream", RecordingStream)

    caplog.set_level(logging.INFO, logger=wakeword.LOG.name)
    with pytest.raises(_Opened):
        wakeword.main()

    # THEN: the service uses the override and never falls back to `default`.
    assert opened_devices and all(d == OVERRIDE for d in opened_devices)
    assert "default" not in opened_devices

    # AND: the startup log line names the override as the capture source.
    startup = [
        r.getMessage() for r in caplog.records
        if r.getMessage().startswith("radiobox-wakeword starting")
    ]
    assert len(startup) == 1
    assert f"source={OVERRIDE}" in startup[0]
