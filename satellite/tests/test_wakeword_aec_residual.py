"""Tests for AEC residual RMS plumbing in alsa_frames and run_loop.

Groups 1-2: exercise the real alsa_frames() function by patching
sounddevice.InputStream at the boundary.

Group 3: exercise run_loop's periodic aec.residual log emission by stubbing
alsa_frames (matching the pattern used in other satellite test files) and
pre-loading the residual accumulator with synthetic data.
"""
from __future__ import annotations

import logging
import math
import threading
import time
from pathlib import Path
from unittest.mock import MagicMock, patch

import numpy as np
import pytest
from tests.conftest import build_cfg

# Use the same import pattern as the other satellite tests.
try:
    import config
    import capture
    import detect_loop
except ModuleNotFoundError:
    import sys
    sys.path.insert(0, "src")
    import capture
    import config
    import detect_loop


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

FRAME_SAMPLES = capture.FRAME_SAMPLES  # 1280


def _sine_rms_int16(amplitude: int, n_samples: int) -> np.ndarray:
    """Generate a pure sine wave at the given int16 amplitude."""
    t = np.arange(n_samples, dtype=np.float64)
    # 400 Hz
    freq = 400.0
    samples = amplitude * np.sin(2 * math.pi * freq * t / capture.SAMPLE_RATE)
    return samples.astype(np.int16)


def _dbfs(amplitude: int) -> float:
    """Theoretical dBFS for a sine wave with the given peak amplitude."""
    # RMS of a sine = amplitude / sqrt(2); dBFS = 20*log10(rms/32768)
    rms = amplitude / math.sqrt(2)
    return 20.0 * math.log10(rms / 32768.0)


def _make_fake_input_stream(stereo_chunks: list[np.ndarray], channels_holder: list):
    """Return a context-manager mock that feeds stereo_chunks via the callback.

    stereo_chunks: list of (N, 2) int16 arrays.
    channels_holder: a mutable 1-element list; we record the channels= kwarg here.

    __exit__ joins the feed thread so all callbacks — including the R-channel
    accumulator update — have completed before the caller inspects state.
    """
    class FakeInputStream:
        def __init__(self, device=None, samplerate=None, channels=1,
                     dtype=None, blocksize=0, latency=None, callback=None):
            channels_holder[0] = channels
            self._callback = callback
            self._chunks = list(stereo_chunks)
            self._thread: threading.Thread | None = None

        def __enter__(self):
            # Feed all chunks synchronously in a background thread so the
            # generator can consume them from its queue.
            def _feed():
                for chunk in self._chunks:
                    if self._callback is not None:
                        self._callback(chunk, len(chunk), None, None)
                    time.sleep(0.0)  # yield

            self._thread = threading.Thread(target=_feed, daemon=True)
            self._thread.start()
            return self

        def __exit__(self, *args):
            # Join the feed thread so all PortAudio callback side-effects
            # (including _aec_residual.add()) are complete before callers
            # inspect state.
            if self._thread is not None:
                self._thread.join(timeout=2.0)

    return FakeInputStream


# ---------------------------------------------------------------------------
# 1.1 — stereo path: iterator yields mono L frames, R-channel RMS accessible
# ---------------------------------------------------------------------------

# spec: wake-word-loop/residual-rms-is-logged-continuously-during-normal-operation-on-a-hardware-aec-host
def test_alsa_frames_stereo_yields_mono_l_and_residual_rms_reported(monkeypatch):
    """alsa_frames(..., hardware_aec=True) MUST:
    - open the stream with channels=2
    - yield only L-channel (mono) int16 frames of FRAME_SAMPLES length
    - report residual_rms_dbfs() within ±1 dB of the R-channel's known dBFS
    """
    # R channel: −20 dBFS sine (amplitude ≈ 3277 ≈ 32768 * 10^(−20/20))
    R_AMPLITUDE = int(32768 * 10 ** (-20.0 / 20.0))  # ~3277
    N_SAMPLES = FRAME_SAMPLES * 4  # four frames worth

    l_pcm = np.zeros(N_SAMPLES, dtype=np.int16)
    r_pcm = _sine_rms_int16(R_AMPLITUDE, N_SAMPLES)

    # Build stereo chunk: (N_SAMPLES, 2)
    stereo = np.stack([l_pcm, r_pcm], axis=1)
    # Feed as two equal chunks
    chunk_size = N_SAMPLES // 2
    chunks = [stereo[:chunk_size], stereo[chunk_size:]]

    channels_holder = [None]
    FakeInputStream = _make_fake_input_stream(chunks, channels_holder)

    # Reset the accumulator before the test.
    monkeypatch.setattr(capture, "_aec_residual", capture._AecResidualAccumulator())

    with patch("sounddevice.InputStream", FakeInputStream):
        gen = capture.alsa_frames("fake_device", hardware_aec=True)
        frames_collected = []
        for _ in range(4):
            frames_collected.append(next(gen))
        # Note: production callback does `_aec_residual.add(R)` *before*
        # `q.put_nowait(L)`. Consuming N frames via next(gen) therefore
        # guarantees the accumulator has received ≥N frames of R data — no
        # extra synchronisation needed for the rms_db read below.

    # channels= must have been 2
    assert channels_holder[0] == 2, (
        f"hardware_aec=True must open channels=2; got {channels_holder[0]}"
    )

    # Each yielded frame must be 1-D, length FRAME_SAMPLES, dtype int16
    for i, f in enumerate(frames_collected):
        assert f.ndim == 1, f"frame {i} must be 1-D (mono); shape={f.shape}"
        assert f.shape == (FRAME_SAMPLES,), (
            f"frame {i} must have length {FRAME_SAMPLES}; shape={f.shape}"
        )
        assert f.dtype == np.int16, f"frame {i} must be int16; dtype={f.dtype}"

    # L channel was all zeros, so all yielded samples must be 0.
    for i, f in enumerate(frames_collected):
        assert np.all(f == 0), f"frame {i} must equal the L channel (zeros)"

    # R-channel RMS should be near −20 dBFS.
    rms_db = capture.residual_rms_dbfs()
    expected_db = _dbfs(R_AMPLITUDE)
    assert rms_db is not None, "residual_rms_dbfs() must return a value after stereo capture"
    assert abs(rms_db - expected_db) <= 1.0, (
        f"R-channel RMS should be within ±1 dB of {expected_db:.1f} dBFS; got {rms_db:.1f}"
    )


# ---------------------------------------------------------------------------
# 1.2 — mono path: channels=1, residual accessor reports sentinel
# ---------------------------------------------------------------------------

def test_alsa_frames_mono_opens_channels_1_and_no_residual(monkeypatch):
    """alsa_frames(..., hardware_aec=False) MUST:
    - open the stream with channels=1
    - leave residual_rms_dbfs() in the sentinel "no data" state (returns None)
    """
    N_SAMPLES = FRAME_SAMPLES * 2
    # Mono chunks: (N_SAMPLES, 1)
    mono = np.zeros((N_SAMPLES, 1), dtype=np.int16)
    chunks = [mono]

    channels_holder = [None]

    class FakeInputStream:
        def __init__(self, device=None, samplerate=None, channels=1,
                     dtype=None, blocksize=0, latency=None, callback=None):
            channels_holder[0] = channels
            self._callback = callback

        def __enter__(self):
            if self._callback is not None:
                # Feed one mono chunk
                self._callback(np.zeros((FRAME_SAMPLES * 2, 1), dtype=np.int16),
                                FRAME_SAMPLES * 2, None, None)
            return self

        def __exit__(self, *args):
            pass

    # Reset accumulator state.
    monkeypatch.setattr(capture, "_aec_residual", capture._AecResidualAccumulator())

    with patch("sounddevice.InputStream", FakeInputStream):
        gen = capture.alsa_frames("fake_device", hardware_aec=False)
        next(gen)  # consume one frame

    assert channels_holder[0] == 1, (
        f"hardware_aec=False must open channels=1; got {channels_holder[0]}"
    )

    # residual_rms_dbfs() must report None (sentinel = no residual data)
    result = capture.residual_rms_dbfs()
    assert result is None, (
        f"mono path must report no residual data; got {result!r}"
    )


# ---------------------------------------------------------------------------
# 1.3 — dBFS floor: all-zero R channel reports −120 dB, no log(0) error
# ---------------------------------------------------------------------------

# spec: wake-word-loop/residual-rms-is-logged-continuously-during-normal-operation-on-a-hardware-aec-host
def test_alsa_frames_zero_r_channel_reports_floor(monkeypatch):
    """When all R-channel samples are zero, residual_rms_dbfs() must return
    exactly the documented floor (−120.0 dB) rather than raising or returning −inf.
    """
    N_SAMPLES = FRAME_SAMPLES * 2
    # Stereo, both channels zero
    stereo = np.zeros((N_SAMPLES, 2), dtype=np.int16)
    chunks = [stereo]

    channels_holder = [None]
    FakeInputStream = _make_fake_input_stream(chunks, channels_holder)

    monkeypatch.setattr(capture, "_aec_residual", capture._AecResidualAccumulator())

    with patch("sounddevice.InputStream", FakeInputStream):
        gen = capture.alsa_frames("fake_device", hardware_aec=True)
        for _ in range(2):
            next(gen)

    rms_db = capture.residual_rms_dbfs()
    assert rms_db is not None, "stereo path must return a value even for silent R"
    assert rms_db == capture.AEC_RESIDUAL_FLOOR_DBFS, (
        f"silent R channel must return floor {capture.AEC_RESIDUAL_FLOOR_DBFS}; "
        f"got {rms_db}"
    )
    assert math.isfinite(rms_db), f"floor must be finite, not {rms_db}"
    assert rms_db == -120.0, f"floor must be exactly −120.0 dB; got {rms_db}"


# ---------------------------------------------------------------------------
# Helpers for Group 3 — run_loop frame counter + journald emission tests
# ---------------------------------------------------------------------------

def _alsa_cfg(*, hardware_aec: bool = False) -> config.Config:
    return build_cfg(
        capture_ms=1000,
        hardware_aec=hardware_aec,
    )


class _NeverWakeModel:
    """Model that never crosses the confidence threshold — run_loop drains all
    frames and returns cleanly via StopIteration."""

    def predict(self, frame):
        return {"hey_jarvis": 0.0}

    def reset(self):
        pass


def _make_aec_fake_frames(n_frames: int, *, hardware_aec: bool):
    """Return a factory callable that produces n_frames of silence and also
    pre-loads the _aec_residual accumulator with synthetic R-channel energy
    so residual_rms_dbfs() returns a real value.

    The accumulated data represents a −30 dBFS constant on R.
    """
    # Use a constant value so the RMS is precisely known.
    # 32768 * 10^(-30/20) ≈ 1036
    R_LEVEL = int(32768 * 10 ** (-30.0 / 20.0))

    def fake_alsa_frames(device, **kwargs):
        for _ in range(n_frames):
            if hardware_aec:
                # Load synthetic R-channel data into the accumulator.
                r_samples = np.full(capture.FRAME_SAMPLES, R_LEVEL, dtype=np.int16)
                capture._aec_residual.add(r_samples)
            yield np.zeros(capture.FRAME_SAMPLES, dtype=np.int16)

    return fake_alsa_frames


# ---------------------------------------------------------------------------
# 3.1 — run_loop with hardware_aec=True emits exactly one aec.residual line
# ---------------------------------------------------------------------------

# spec: wake-word-loop/residual-rms-is-logged-continuously-during-normal-operation-on-a-hardware-aec-host
def test_run_loop_emits_one_aec_residual_log_per_125_frames(monkeypatch, caplog):
    """run_loop processing 125 frames with hardware_aec=True MUST emit exactly
    one 'aec.residual rms_db=...' log record with a numeric rms_db value."""
    cfg = _alsa_cfg(hardware_aec=True)
    # Reset the accumulator so there's no leftover state from other tests.
    monkeypatch.setattr(capture, "_aec_residual", capture._AecResidualAccumulator())

    fake_frames = _make_aec_fake_frames(125, hardware_aec=True)

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", fake_frames)
        m.setattr(detect_loop, "Model", lambda wakeword_models: _NeverWakeModel())

        with caplog.at_level(logging.INFO, logger="radiobox.wakeword"):
            detect_loop.run_loop(cfg)

    aec_records = [
        r for r in caplog.records
        if r.getMessage().startswith("aec.residual")
    ]
    assert len(aec_records) == 1, (
        f"expected exactly 1 aec.residual record after 125 frames; "
        f"got {len(aec_records)}: {[r.getMessage() for r in aec_records]}"
    )

    msg = aec_records[0].getMessage()
    # Message must be of the form "aec.residual rms_db=<float>"
    assert "rms_db=" in msg, f"log message must contain 'rms_db='; got {msg!r}"
    rms_part = msg.split("rms_db=")[1]
    try:
        rms_value = float(rms_part)
    except ValueError:
        pytest.fail(f"rms_db value in log is not numeric: {rms_part!r}")
    assert math.isfinite(rms_value), f"rms_db must be finite; got {rms_value}"


# ---------------------------------------------------------------------------
# 3.2 — run_loop with hardware_aec=False emits zero aec.residual lines
# ---------------------------------------------------------------------------

def test_run_loop_no_aec_residual_log_on_mono_path(monkeypatch, caplog):
    """run_loop processing 125 frames with hardware_aec=False MUST emit zero
    'aec.residual' log records."""
    cfg = _alsa_cfg(hardware_aec=False)
    monkeypatch.setattr(capture, "_aec_residual", capture._AecResidualAccumulator())

    fake_frames = _make_aec_fake_frames(125, hardware_aec=False)

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", fake_frames)
        m.setattr(detect_loop, "Model", lambda wakeword_models: _NeverWakeModel())

        with caplog.at_level(logging.INFO, logger="radiobox.wakeword"):
            detect_loop.run_loop(cfg)

    aec_records = [
        r for r in caplog.records
        if r.getMessage().startswith("aec.residual")
    ]
    assert len(aec_records) == 0, (
        f"hardware_aec=False must emit zero aec.residual records; "
        f"got {len(aec_records)}: {[r.getMessage() for r in aec_records]}"
    )
