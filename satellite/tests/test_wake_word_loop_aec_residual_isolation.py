"""wake-word-loop: residual (R-channel) logging is isolated from wake detection.

The same L-channel signal is driven through the real `capture.alsa_frames`
(PortAudio stubbed at `sounddevice.InputStream`) and the real `run_loop`:

- on a non-AEC host (mono stream) the detector, the `/listen` dispatch and
  the log stream match fixture mode on the same PCM, and no `aec.residual`
  line appears;
- on a hardware-AEC host (stereo stream, loud R residual) the detector sees
  the identical frames, fires with the identical confidence, and `/listen`
  receives the identical request, exactly once.

The signal is a seeded noise lead-in longer than the detect loop's ~10 s
residual cadence (125 frames) followed by the wake recording, so the
residual emission step runs BEFORE the wake on every run.
"""
from __future__ import annotations

import hashlib
import io
import logging
import threading
import time
import wave
from pathlib import Path
from unittest.mock import patch

import numpy as np
import pytest

import ack
import capture
import detect_loop
import dispatch
import warmup
from tests.conftest import build_cfg

REPO_ROOT = Path(__file__).resolve().parents[2]
RADIO4_WAV = REPO_ROOT / "sounds" / "wake-play-radio4.wav"

# Frames of seeded noise before the wake recording: more than the detect
# loop's 125-frame residual cadence, so an emission happens pre-wake.
_LEAD_IN_FRAMES = 140
# The detector fires on this frame of the L signal (and only on it).
_WAKE_FRAME = _LEAD_IN_FRAMES + 3


def _read_pcm(path: Path) -> np.ndarray:
    with wave.open(str(path), "rb") as r:
        return np.frombuffer(r.readframes(r.getnframes()), dtype=np.int16).copy()


def _signal() -> np.ndarray:
    """L-channel signal: seeded low noise lead-in, then the wake recording."""
    rng = np.random.default_rng(11)
    lead = rng.integers(-300, 300, size=_LEAD_IN_FRAMES * capture.FRAME_SAMPLES, dtype=np.int16)
    return np.concatenate((lead, _read_pcm(RADIO4_WAV)))


def _write_wav(path: Path, pcm: np.ndarray) -> Path:
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(capture.SAMPLE_RATE)
        w.writeframes(pcm.tobytes())
    return path


class _RecordingModel:
    """Detector double: records a digest of every frame it scores and derives
    its confidence from the frame CONTENT, so a different input signal would
    produce a different score."""

    def __init__(self, wake_digest: str, seen: list):
        self._wake_digest = wake_digest
        self._seen = seen

    def predict(self, frame, **kwargs):
        digest = hashlib.sha1(np.ascontiguousarray(frame).tobytes()).hexdigest()
        self._seen.append(digest)
        if digest == self._wake_digest:
            # Content-derived confidence in [0.9, 1.0).
            return {"hey_jarvis": 0.9 + (int(digest[:4], 16) % 1000) / 10000.0}
        return {"hey_jarvis": 0.0}

    def reset(self):
        pass


class _FakeResp:
    status_code = 200
    text = ""

    def json(self):
        return {}

    def raise_for_status(self):
        pass


class _Drained(BaseException):
    """Raised by a reopened fake stream; BaseException so alsa_frames' own
    reopen-on-error handler does not swallow it."""


def _stream_class(
    pcm: np.ndarray, *, residual: np.ndarray | None, channels_seen: list, fed: threading.Event
):
    """`sounddevice.InputStream` double feeding `pcm` as L (and `residual` as
    R when given) through the production callback, with back-pressure on the
    capture queue so no chunk is dropped. The PCM is fed once: a reopen
    delivers nothing more (`fed` is set when the feed is complete)."""

    class FakeInputStream:
        def __init__(self, *, channels=1, callback=None, **kwargs):
            channels_seen.append(channels)
            self._callback = callback
            self._thread = None

        def __enter__(self):
            q = capture._capture_queue
            if len(channels_seen) > 1:
                # A reopen after the fed PCM ran out: end the capture.
                raise _Drained()

            def _feed():
                n = len(pcm) // capture.FRAME_SAMPLES
                for i in range(n):
                    sl = slice(i * capture.FRAME_SAMPLES, (i + 1) * capture.FRAME_SAMPLES)
                    if residual is None:
                        block = pcm[sl].reshape(-1, 1)
                    else:
                        block = np.stack([pcm[sl], residual[sl]], axis=1)
                    deadline = time.monotonic() + 20.0
                    while q.qsize() >= 32 and time.monotonic() < deadline:
                        time.sleep(0.001)
                    self._callback(block, len(block), None, None)
                fed.set()

            self._thread = threading.Thread(target=_feed, daemon=True)
            self._thread.start()
            return self

        def __exit__(self, *args):
            return False

    return FakeInputStream


def _wait_for(condition, *, timeout_s: float = 20.0) -> bool:
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        if condition():
            return True
        time.sleep(0.01)
    return condition()


def _run(
    monkeypatch, caplog, *, pcm: np.ndarray, fixture_path: Path, input_mode: str,
    hardware_aec: bool, residual=None,
):
    """Run the wake loop over `pcm`; return what the detector saw, the
    `/listen` posts, the stream channel counts and the log messages. The
    frame positions of the wake turn are left on `_run.turn_frames` and the
    log messages emitted before the turn on `_run.pre_wake_logs`."""
    n_frames = len(pcm) // capture.FRAME_SAMPLES
    wake_frame = pcm[(_WAKE_FRAME - 1) * capture.FRAME_SAMPLES:_WAKE_FRAME * capture.FRAME_SAMPLES]
    wake_digest = hashlib.sha1(wake_frame.tobytes()).hexdigest()

    seen: list = []
    calls: list = []
    channels_seen: list = []
    residual_blocks: list = []
    turn_frames: list = []
    pre_wake_logs: list = []
    consumed = [0]
    lock = threading.Lock()

    def fake_post(url, files=None, headers=None, timeout=None, **kwargs):
        with lock:
            calls.append((url, files))
        return _FakeResp()

    cfg = build_cfg(
        input_mode=input_mode,
        fixture_path=fixture_path,
        hardware_aec=hardware_aec,
        confidence=0.5,
        capture_ms=4000,
        vad_no_speech_ms=200,
    )
    caplog.clear()
    with monkeypatch.context() as m:
        acc = capture._AecResidualAccumulator()
        real_add = acc.add

        def counting_add(samples):
            residual_blocks.append(len(samples))
            return real_add(samples)

        acc.add = counting_add
        m.setattr(capture, "_aec_residual", acc)
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(ack, "play_tick", lambda cfg_arg: None)
        m.setattr(ack, "schedule_deferred_ack", lambda grace_ms, turn_id="": None)
        m.setattr(warmup, "start_warmup", lambda cfg_arg: None)
        m.setattr(detect_loop, "Model", lambda **kwargs: _RecordingModel(wake_digest, seen))
        real_turn = detect_loop.wake_turn.handle_wake_turn

        def recording_turn(*args, **kwargs):
            # Frame position at which the turn starts, and at which it hands
            # the captured window to dispatch: deterministic under the fake
            # stream, so any delay or extra read shows up as a shift.
            start = consumed[0]
            pre_wake_logs.extend(r.getMessage() for r in caplog.records)
            out = real_turn(*args, **kwargs)
            turn_frames.append((start, consumed[0]))
            return out

        m.setattr(detect_loop.wake_turn, "handle_wake_turn", recording_turn)
        real_alsa = capture.alsa_frames
        real_fixture = capture.fixture_frames

        def counting_fixture(path):
            for frame in real_fixture(path):
                consumed[0] += 1
                yield frame

        m.setattr(capture, "fixture_frames", counting_fixture)
        fed = threading.Event()

        def until_drained(device, **kw):
            # The live stream never ends; stop once the fed PCM is consumed.
            gen = real_alsa(device, **kw)
            for _ in range(n_frames):
                if (
                    fed.is_set()
                    and capture._capture_queue.empty()
                    and capture._capture_backlog.buf.size < capture.FRAME_SAMPLES
                ):
                    return
                try:
                    frame = next(gen)
                except _Drained:
                    return
                consumed[0] += 1
                yield frame

        m.setattr(capture, "alsa_frames", until_drained)
        stream = _stream_class(
            pcm, residual=residual, channels_seen=channels_seen, fed=fed
        )
        with patch("sounddevice.InputStream", stream):
            with caplog.at_level(logging.INFO, logger="radiobox.wakeword"):
                detect_loop.run_loop(cfg)
                # alsa-mode dispatch runs on a daemon thread per turn.
                _wait_for(lambda: any(u.endswith("/listen") for u, _ in calls))
    listens = [f for u, f in calls if u.endswith("/listen")]
    _run.residual_blocks = residual_blocks
    _run.turn_frames = turn_frames
    _run.pre_wake_logs = pre_wake_logs
    # Up to and including the wake: frames scored after the turn depend on
    # the post-turn ghost-wake flush, which is timing, not residual logging.
    seen = seen[: seen.index(wake_digest) + 1] if wake_digest in seen else seen
    return seen, listens, channels_seen, [r.getMessage() for r in caplog.records]


def _fields(files) -> dict:
    return {name: part[1] for name, part in files if part[0] is None}


def _wav(files) -> bytes:
    (wav,) = [v for n, v in files if n == "file"]
    return wav[1]


def _wav_pcm(files) -> bytes:
    with wave.open(io.BytesIO(_wav(files)), "rb") as w:
        assert (w.getnchannels(), w.getframerate()) == (1, capture.SAMPLE_RATE)
        return w.readframes(w.getnframes())


# spec: wake-word-loop/non-aec-host-keeps-mono-capture-unchanged
def test_non_aec_host_opens_mono_and_behaves_as_fixture_mode_without_residual_lines(
    monkeypatch, caplog, tmp_path
):
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")
    pcm = _signal()
    wav_path = _write_wav(tmp_path / "signal.wav", pcm)
    fx_seen, fx_listens, fx_channels, fx_logs = _run(
        monkeypatch, caplog, pcm=pcm, fixture_path=wav_path,
        input_mode="fixture", hardware_aec=False,
    )
    fx_turn = _run.turn_frames
    seen, listens, channels, logs = _run(
        monkeypatch, caplog, pcm=pcm, fixture_path=wav_path,
        input_mode="alsa", hardware_aec=False,
    )

    # Mono capture, opened exactly as before.
    assert channels == [1], f"non-AEC host must open the stream mono; got {channels}"
    # Fixture mode never opens a capture device at all.
    assert fx_channels == []
    # The detect loop passed its residual cadence before the wake (more than
    # 125 frames scored), yet no residual metric on either path.
    assert len(seen) == _WAKE_FRAME and len(fx_seen) == _WAKE_FRAME
    assert not [m for m in logs + fx_logs if m.startswith("aec.residual")]
    assert _run.residual_blocks == [], "mono path never feeds the residual accumulator"
    # Detection unchanged: the detector scores the same frames as fixture mode.
    assert seen == fx_seen
    # The turn starts on the same frame and captures the same span.
    assert _run.turn_frames == fx_turn and len(fx_turn) == 1, (_run.turn_frames, fx_turn)
    # Dispatch unchanged: one /listen, same fields and the same captured WAV.
    assert len(listens) == 1 and len(fx_listens) == 1, (listens, fx_listens)
    assert _fields(listens[0]) == _fields(fx_listens[0])
    assert set(_fields(listens[0])) == {
        "source", "capture_ms", "wake_confidence", "wake_model"
    }
    # The uploaded audio is the mono input itself: a contiguous window of the
    # L PCM, untouched, on the device path and in fixture mode alike (fixture
    # mode uploads the fixture file itself, by design).
    pcm_bytes = pcm.tobytes()
    for files in (listens[0], fx_listens[0]):
        audio = _wav_pcm(files)
        assert len(audio) > 0 and audio in pcm_bytes


# spec: wake-word-loop/residual-logging-does-not-perturb-wake-detection
def test_residual_logging_leaves_detection_and_listen_dispatch_identical(
    monkeypatch, caplog
):
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")
    pcm = _signal()
    # A loud residual on R: if it leaked into detection or the upload, the
    # frames and the WAV would differ.
    rng = np.random.default_rng(7)
    residual = rng.integers(-20000, 20000, size=len(pcm), dtype=np.int16)

    mono_seen, mono_listens, mono_channels, _ = _run(
        monkeypatch, caplog, pcm=pcm, fixture_path=RADIO4_WAV,
        input_mode="alsa", hardware_aec=False,
    )
    mono_turn = _run.turn_frames
    seen, listens, channels, logs = _run(
        monkeypatch, caplog, pcm=pcm, fixture_path=RADIO4_WAV,
        input_mode="alsa", hardware_aec=True, residual=residual,
    )

    assert channels == [2], f"hardware-AEC host opens stereo; got {channels}"
    assert mono_channels == [1]
    # Residual logging is active on this path: the accumulator is fed from R
    # and the periodic emission ran BEFORE the wake, reporting the loud R.
    assert sum(_run.residual_blocks) > 0
    emitted = [m for m in _run.pre_wake_logs if m.startswith("aec.residual")]
    assert len(emitted) == 1, emitted
    assert float(emitted[0].split("rms_db=")[1]) > -20.0, emitted
    # Detection: identical frames scored, identical confidence dispatched.
    assert len(seen) == _WAKE_FRAME
    assert seen == mono_seen
    assert _fields(listens[0])["wake_confidence"] == _fields(mono_listens[0])["wake_confidence"]
    # Timing: the turn starts on the same frame (no delay between the wake
    # and the turn) and hands over the window after the same number of
    # frames (no delay before dispatch).
    assert _run.turn_frames == mono_turn and len(mono_turn) == 1, (_run.turn_frames, mono_turn)
    assert mono_turn[0][0] == _WAKE_FRAME
    # Dispatch: exactly one POST (no added retries), no extra fields, same audio.
    assert len(listens) == 1 and len(mono_listens) == 1, (listens, mono_listens)
    assert _fields(listens[0]) == _fields(mono_listens[0])
    assert set(_fields(listens[0])) == {
        "source", "capture_ms", "wake_confidence", "wake_model"
    }
    assert _wav(listens[0]) == _wav(mono_listens[0])
