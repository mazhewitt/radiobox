"""Capture-stall recovery reopens the SAME configured device.

alsa_frames() tears down and reopens the capture stream on a read stall or a
raised overflow/xrun status, backs off while the device is unavailable, and
keeps yielding frames to the detect loop. This file pins that every reopen
targets the device the service was configured with, not whatever PortAudio
would pick by default.
"""
from __future__ import annotations

import threading

import numpy as np

try:
    import capture
except ModuleNotFoundError:
    import sys
    sys.path.insert(0, "src")
    import capture

FRAME_SAMPLES = capture.FRAME_SAMPLES
CONFIGURED_DEVICE = "hw:XVF3800,0"


def _mono_chunk() -> np.ndarray:
    return np.zeros((FRAME_SAMPLES, 1), dtype=np.int16)


class _RecordingSleep:
    """Stands in for capture's time module: records back-off sleeps without
    waiting, and leaves every other time function untouched."""

    def __init__(self, real_time):
        self._real = real_time
        self.sleeps: list[float] = []

    def sleep(self, seconds):
        self.sleeps.append(seconds)

    def __getattr__(self, name):
        return getattr(self._real, name)


# spec: wake-word-loop/capture-stall-recovers-by-reopening-the-stream
def test_capture_stall_and_xrun_reopen_same_configured_device(monkeypatch):
    monkeypatch.setattr(capture, "READ_TIMEOUT_S", 0.05)
    monkeypatch.setattr(capture, "REOPEN_BACKOFF_INITIAL_S", 0.01)
    monkeypatch.setattr(capture, "REOPEN_BACKOFF_MAX_S", 0.04)
    fake_time = _RecordingSleep(capture.time)
    monkeypatch.setattr(capture, "time", fake_time)

    opened_devices: list[object] = []
    lock = threading.Lock()

    class ScriptedStream:
        """Open 1 stalls after two chunks; open 2 raises an xrun status and
        keeps feeding; opens 3-4 fail (device unavailable); open 5 onward feeds steadily."""

        def __init__(self, **kwargs):
            with lock:
                opened_devices.append(kwargs.get("device"))
                self._n = len(opened_devices)
            if self._n in (3, 4):
                raise OSError("capture device unavailable")
            self._cb = kwargs["callback"]
            self._stop = threading.Event()
            self._t: threading.Thread | None = None

        def __enter__(self):
            cb, n, stop = self._cb, self._n, self._stop

            def _feed():
                if n == 1:
                    for _ in range(2):
                        cb(_mono_chunk(), FRAME_SAMPLES, None, None)
                elif n == 2:
                    # Keeps feeding after the overflow status, so only the
                    # status (never a stall) can end this open.
                    cb(_mono_chunk(), FRAME_SAMPLES, None, "input overflow")
                    while not stop.is_set():
                        cb(_mono_chunk(), FRAME_SAMPLES, None, None)
                        stop.wait(0.002)
                else:
                    while not stop.is_set():
                        cb(_mono_chunk(), FRAME_SAMPLES, None, None)
                        stop.wait(0.005)

            self._t = threading.Thread(target=_feed, daemon=True)
            self._t.start()
            return self

        def __exit__(self, *args):
            self._stop.set()
            if self._t is not None:
                self._t.join(timeout=1.0)
            return False

    monkeypatch.setattr(capture.sd, "InputStream", ScriptedStream)
    gen = capture.alsa_frames(CONFIGURED_DEVICE, hardware_aec=False)
    # Frames 1-2 come from open 1; the rest only arrive once the stream has
    # been reopened through the stall, the xrun and the unavailable device.
    frames = [next(gen) for _ in range(6)]
    gen.close()

    assert len(opened_devices) >= 5, (
        f"stall, xrun and unavailable device must each drive a reopen; "
        f"opened {len(opened_devices)} time(s)"
    )
    assert all(d == CONFIGURED_DEVICE for d in opened_devices), (
        f"every reopen must target the configured device; got {opened_devices}"
    )
    for f in frames:
        assert f.shape == (FRAME_SAMPLES,)
        assert f.dtype == np.int16
    # Rate limit: every reopen waits a back-off first, and consecutive failed
    # opens grow the wait (capped) rather than busy-looping.
    assert len(fake_time.sleeps) == len(opened_devices) - 1
    assert all(0.01 <= s <= 0.04 for s in fake_time.sleeps), fake_time.sleeps
    assert max(fake_time.sleeps) > min(fake_time.sleeps), (
        f"back-off must grow while the device stays unavailable: "
        f"{fake_time.sleeps}"
    )


# spec: wake-word-loop/capture-stall-recovers-by-reopening-the-stream
def test_capture_xrun_status_reopens_same_device_while_frames_still_flow(
    monkeypatch,
):
    # A read wait far longer than the feed interval: the stream never stalls,
    # so only the raised overflow status can drive the reopen.
    monkeypatch.setattr(capture, "READ_TIMEOUT_S", 30.0)
    monkeypatch.setattr(capture, "REOPEN_BACKOFF_INITIAL_S", 0.01)
    fake_time = _RecordingSleep(capture.time)
    monkeypatch.setattr(capture, "time", fake_time)

    opened_devices: list[object] = []
    lock = threading.Lock()

    class SteadyStream:
        """Feeds steadily on every open; the first open's first callback
        carries an xrun status."""

        def __init__(self, **kwargs):
            with lock:
                opened_devices.append(kwargs.get("device"))
                self._n = len(opened_devices)
            self._cb = kwargs["callback"]
            self._stop = threading.Event()
            self._t: threading.Thread | None = None

        def __enter__(self):
            cb, n, stop = self._cb, self._n, self._stop

            def _feed():
                status = "input overflow" if n == 1 else None
                while not stop.is_set():
                    cb(_mono_chunk(), FRAME_SAMPLES, None, status)
                    status = None
                    stop.wait(0.002)

            self._t = threading.Thread(target=_feed, daemon=True)
            self._t.start()
            return self

        def __exit__(self, *args):
            self._stop.set()
            if self._t is not None:
                self._t.join(timeout=1.0)
            return False

    monkeypatch.setattr(capture.sd, "InputStream", SteadyStream)
    gen = capture.alsa_frames(CONFIGURED_DEVICE, hardware_aec=False)
    frames = []
    # Bounded by frame count, not wall time: without status handling open 1
    # would feed forever and the loop would exhaust its budget.
    for _ in range(500):
        frames.append(next(gen))
        with lock:
            reopened = len(opened_devices) >= 2
        if reopened:
            break
    # Frames keep flowing from the reopened stream.
    after_reopen = [next(gen) for _ in range(3)]
    gen.close()

    assert len(opened_devices) >= 2, (
        "a raised overflow/xrun status must tear down and reopen the stream "
        f"even while chunks still arrive; opened {len(opened_devices)} time(s)"
    )
    assert all(d == CONFIGURED_DEVICE for d in opened_devices), opened_devices
    for f in frames + after_reopen:
        assert f.shape == (FRAME_SAMPLES,)
        assert f.dtype == np.int16
    # The reopen waited the initial back-off before reopening.
    assert fake_time.sleeps[:1] == [0.01], fake_time.sleeps
