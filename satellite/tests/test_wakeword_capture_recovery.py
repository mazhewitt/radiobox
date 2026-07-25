"""Capture-loop self-healing: bounded read, status-flag reopen, backoff.

Covers the PREVENT half of the wakeword-self-healing-audio-loop change:
the PortAudio/ALSA capture feeder can wedge under loud playback through the
shared XVF3800. alsa_frames() must bound its queue read, react to a raised
overflow/xrun status, tear down + reopen the stream to recover, and rate-limit
reopen attempts when the device stays absent — all without exiting the detect
loop or needing a process restart.
"""
from __future__ import annotations

import threading
import time
from unittest.mock import patch

import numpy as np

try:
    import capture
    import wakeword
except ModuleNotFoundError:
    import sys
    sys.path.insert(0, "src")
    import capture
    import config
    import detect_loop
    import wakeword

FRAME_SAMPLES = capture.FRAME_SAMPLES


def _mono_chunk() -> np.ndarray:
    return np.zeros((FRAME_SAMPLES, 1), dtype=np.int16)


# ---------------------------------------------------------------------------
# 2.1 / 2.2 / 2.5 — a stalled stream (frames stop arriving) is reopened, and
# the detect loop resumes without the generator exiting. With the OLD
# unbounded q.get() this hangs forever and the test times out (TDD red).
# ---------------------------------------------------------------------------

def test_capture_reopens_after_stall(monkeypatch):
    monkeypatch.setattr(capture, "READ_TIMEOUT_S", 0.05)
    monkeypatch.setattr(capture, "REOPEN_BACKOFF_INITIAL_S", 0.0)
    monkeypatch.setattr(capture, "REOPEN_BACKOFF_MAX_S", 0.0)

    open_count = [0]

    class StallingStream:
        def __init__(self, **kwargs):
            self._cb = kwargs["callback"]
            open_count[0] += 1

        def __enter__(self):
            cb = self._cb

            def _feed():
                # Deliver two frames then go permanently silent (the wedge).
                for _ in range(2):
                    cb(_mono_chunk(), FRAME_SAMPLES, None, None)

            threading.Thread(target=_feed, daemon=True).start()
            return self

        def __exit__(self, *args):
            return False

    with patch("sounddevice.InputStream", StallingStream):
        gen = capture.alsa_frames("dev", hardware_aec=False)
        frames = [next(gen) for _ in range(3)]

    assert open_count[0] >= 2, (
        f"stalled stream must be reopened; opened {open_count[0]} time(s)"
    )
    for f in frames:
        assert f.shape == (FRAME_SAMPLES,)
        assert f.dtype == np.int16


# ---------------------------------------------------------------------------
# 2.3 — a raised overflow/xrun status drives reopen (not just a log line).
# READ_TIMEOUT_S is kept long so a reopen can only be attributed to the
# status flag, not a read timeout; the test still completes fast.
# ---------------------------------------------------------------------------

def test_capture_reopens_on_status_flag(monkeypatch):
    monkeypatch.setattr(capture, "READ_TIMEOUT_S", 5.0)
    monkeypatch.setattr(capture, "REOPEN_BACKOFF_INITIAL_S", 0.0)
    monkeypatch.setattr(capture, "REOPEN_BACKOFF_MAX_S", 0.0)

    open_count = [0]

    class StatusStream:
        def __init__(self, **kwargs):
            self._cb = kwargs["callback"]
            open_count[0] += 1
            self._n = open_count[0]
            self._stop = threading.Event()
            self._t: threading.Thread | None = None

        def __enter__(self):
            cb, n, stop = self._cb, self._n, self._stop

            def _feed():
                if n == 1:
                    cb(_mono_chunk(), FRAME_SAMPLES, None, None)
                    # Second callback raises a non-empty status (overflow):
                    # the callback sets the status flag *before* queueing.
                    cb(_mono_chunk(), FRAME_SAMPLES, None, "input overflow")
                    # then go silent — recovery must come from the reopen.
                else:
                    # Reopened stream feeds continuously so the test never
                    # waits on the (long) read timeout for its frames.
                    while not stop.is_set():
                        cb(_mono_chunk(), FRAME_SAMPLES, None, None)
                        time.sleep(0.005)

            self._t = threading.Thread(target=_feed, daemon=True)
            self._t.start()
            return self

        def __exit__(self, *args):
            self._stop.set()
            if self._t is not None:
                self._t.join(timeout=1.0)
            return False

    start = time.monotonic()
    with patch("sounddevice.InputStream", StatusStream):
        gen = capture.alsa_frames("dev", hardware_aec=False)
        frames = [next(gen) for _ in range(3)]
    elapsed = time.monotonic() - start

    assert open_count[0] >= 2, "raised status must trigger a stream reopen"
    assert elapsed < 2.0, (
        "reopen must be driven by the status flag, not the read timeout "
        f"(took {elapsed:.2f}s with READ_TIMEOUT_S=5.0)"
    )
    assert len(frames) == 3


# ---------------------------------------------------------------------------
# 2.5 — when the device stays unavailable, reopen attempts are rate-limited
# (backed off, capped) rather than busy-looping. Here the device is absent for
# four opens then returns; the elapsed time proves the back-off was applied,
# and the loop recovers without a process restart. Everything runs on the main
# thread so the generator cannot leak into a later test.
# ---------------------------------------------------------------------------

def test_capture_rate_limits_reopen_when_device_absent(monkeypatch):
    monkeypatch.setattr(capture, "READ_TIMEOUT_S", 0.01)
    monkeypatch.setattr(capture, "REOPEN_BACKOFF_INITIAL_S", 0.05)
    monkeypatch.setattr(capture, "REOPEN_BACKOFF_MAX_S", 0.2)

    attempts = [0]

    class MostlyFailingStream:
        def __init__(self, **kwargs):
            attempts[0] += 1
            self._cb = kwargs["callback"]
            if attempts[0] <= 4:
                raise OSError("no such capture device")

        def __enter__(self):
            cb = self._cb
            threading.Thread(
                target=lambda: cb(_mono_chunk(), FRAME_SAMPLES, None, None),
                daemon=True,
            ).start()
            return self

        def __exit__(self, *args):
            return False

    start = time.monotonic()
    with patch("sounddevice.InputStream", MostlyFailingStream):
        gen = capture.alsa_frames("dev", hardware_aec=False)
        frame = next(gen)  # blocks through 4 backed-off failed opens, then recovers
    elapsed = time.monotonic() - start

    assert attempts[0] == 5, f"expected 4 failures then a recovery; got {attempts[0]}"
    # Back-off before the 5th open: 0.05 + 0.10 + 0.20 + 0.20 = 0.55s. A busy
    # loop would retry these four times in well under 0.5s.
    assert elapsed >= 0.5, (
        f"reopen must be rate-limited/backed-off; only {elapsed:.2f}s elapsed"
    )
    assert frame.shape == (FRAME_SAMPLES,)


# ---------------------------------------------------------------------------
# 2.6 — a healthy continuously-feeding stream is never spuriously reopened.
# ---------------------------------------------------------------------------

def test_capture_healthy_stream_not_reopened(monkeypatch):
    monkeypatch.setattr(capture, "READ_TIMEOUT_S", 0.5)

    open_count = [0]

    class ContinuousStream:
        def __init__(self, **kwargs):
            self._cb = kwargs["callback"]
            open_count[0] += 1
            self._stop = threading.Event()
            self._t: threading.Thread | None = None

        def __enter__(self):
            cb, stop = self._cb, self._stop

            def _feed():
                while not stop.is_set():
                    cb(_mono_chunk(), FRAME_SAMPLES, None, None)
                    time.sleep(0.005)

            self._t = threading.Thread(target=_feed, daemon=True)
            self._t.start()
            return self

        def __exit__(self, *args):
            self._stop.set()
            if self._t is not None:
                self._t.join(timeout=1.0)
            return False

    with patch("sounddevice.InputStream", ContinuousStream):
        gen = capture.alsa_frames("dev", hardware_aec=False)
        frames = [next(gen) for _ in range(10)]

    assert open_count[0] == 1, (
        f"healthy stream must not reopen; opened {open_count[0]} times"
    )
    assert len(frames) == 10
