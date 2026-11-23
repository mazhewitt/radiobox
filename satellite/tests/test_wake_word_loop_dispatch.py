"""wake-word-loop: what a wake turn POSTs to `/listen`, and what happens when
that POST fails.

- A successful dispatch carries the WAV, `source=wakeword` and the capture
  metadata; the per-turn epoch rides beside them, additively.
- Each wake dispatches the epoch the orchestrator minted for that turn, so a
  later wake carries a strictly greater epoch.
- A failed dispatch (HTTP 5xx, timeout, connection refused) is logged once,
  not retried, and the detect loop goes back to listening for the next wake.
"""
from __future__ import annotations

import logging
import time
import wave
from pathlib import Path

import numpy as np
import pytest
import requests

import ack
import capture
import detect_loop
import dispatch
import warmup
from tests.conftest import build_cfg

REPO_ROOT = Path(__file__).resolve().parents[2]
RADIO4_WAV = REPO_ROOT / "sounds" / "wake-play-radio4.wav"

# A body that WOULD arm a follow-up window if it were parsed. A failed
# dispatch must return before reading it.
_FOLLOW_UP_BODY = {"result": {"expecting_followup": True, "followup_window_ms": 5000}}


class _FakeResp:
    def __init__(self, status_code: int, body: dict | None = None):
        self.status_code = status_code
        self.text = "boom" if status_code >= 300 else ""
        self._body = body if body is not None else {}

    def json(self):
        return self._body


def _recording_post(calls: list, outcome):
    """`requests.post` double: records (url, files) and returns or raises
    `outcome` for `/listen`."""

    def fake_post(url, files=None, headers=None, timeout=None, **kwargs):
        calls.append((url, files))
        if isinstance(outcome, Exception):
            raise outcome
        return outcome

    return fake_post


def _listen_posts(calls: list) -> list:
    return [files for url, files in calls if url.endswith("/listen")]


def _fields(files) -> dict:
    """The text form fields of a `/listen` multipart body."""
    return {name: part[1] for name, part in files if part[0] is None}


def _write_twice(src: Path, dst: Path) -> int:
    """Write `src` twice back to back; return the 80 ms frame index where the
    second copy starts."""
    with wave.open(str(src), "rb") as r:
        params = r.getparams()
        pcm = r.readframes(r.getnframes())
    with wave.open(str(dst), "wb") as w:
        w.setparams(params)
        w.writeframes(pcm + pcm)
    return params.nframes // capture.FRAME_SAMPLES + 1


class _TwoWakeModel:
    """Fires on the first frame and again on frame `second_at`."""

    def __init__(self, second_at: int):
        self._frame = 0
        self._second_at = second_at

    def predict(self, frame, **kwargs):
        self._frame += 1
        if self._frame in (1, self._second_at):
            return {"hey_jarvis": 0.99}
        return {"hey_jarvis": 0.0}

    def reset(self):
        pass


def _silence_cues(monkeypatch):
    monkeypatch.setattr(ack, "play_tick", lambda cfg_arg: None)
    monkeypatch.setattr(ack, "schedule_deferred_ack", lambda grace_ms, turn_id="": None)


def _wait_for(condition, *, timeout_s: float = 20.0) -> bool:
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        if condition():
            return True
        time.sleep(0.01)
    return condition()


# ── successful dispatch ─────────────────────────────────────────────────────


# spec: wake-word-loop/successful-dispatch-produces-playback
def test_wake_dispatch_posts_wav_with_source_wakeword_and_capture_metadata(
    monkeypatch, tmp_path
):
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")
    cfg = build_cfg(
        input_mode="fixture",
        fixture_path=RADIO4_WAV,
        confidence=0.5,
        capture_ms=4000,
        vad_no_speech_ms=200,
    )
    calls: list = []
    monkeypatch.setattr(dispatch.requests, "post", _recording_post(calls, _FakeResp(200)))
    _silence_cues(monkeypatch)
    monkeypatch.setattr(
        detect_loop, "Model", lambda **kwargs: _TwoWakeModel(second_at=-1)
    )

    detect_loop.run_loop(cfg)

    posts = _listen_posts(calls)
    assert len(posts) == 1, f"one wake, one /listen POST; got {calls}"
    files = posts[0]
    wav_parts = [v for n, v in files if n == "file"]
    assert len(wav_parts) == 1, f"exactly one WAV part, got {files}"
    filename, wav_bytes, content_type = wav_parts[0]
    assert content_type == "audio/wav"
    assert wav_bytes == RADIO4_WAV.read_bytes(), "the captured WAV is the upload"
    assert _fields(files) == {
        "source": "wakeword",
        "capture_ms": str(cfg.capture_ms),
        "wake_confidence": "0.9900",
        "wake_model": cfg.model_name,
    }


def test_epoch_field_is_additive_to_the_dispatch_contract(monkeypatch):
    cfg = build_cfg()
    calls: list = []
    monkeypatch.setattr(dispatch.requests, "post", _recording_post(calls, _FakeResp(200)))

    dispatch.dispatch(cfg, b"RIFFwav", confidence=0.8, epoch=0)
    dispatch.dispatch(cfg, b"RIFFwav", confidence=0.8, epoch=7)

    without_epoch, with_epoch = _listen_posts(calls)
    legacy = {
        "source": "wakeword",
        "capture_ms": str(cfg.capture_ms),
        "wake_confidence": "0.8000",
        "wake_model": cfg.model_name,
    }
    assert _fields(without_epoch) == legacy
    assert _fields(with_epoch) == {**legacy, "epoch": "7"}, (
        "epoch is added beside the existing fields, none of which change"
    )
    assert [p for p in with_epoch if p[0] != "epoch"] == without_epoch, (
        "apart from the epoch part, the stamped request is byte-identical"
    )


# spec: wake-word-loop/each-wake-dispatch-carries-an-increasing-epoch
def test_each_wake_dispatches_its_turns_strictly_greater_epoch(monkeypatch, tmp_path):
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")
    doubled = tmp_path / "two-wakes.wav"
    second_at = _write_twice(RADIO4_WAV, doubled)
    cfg = build_cfg(capture_ms=1000, vad_no_speech_ms=200)
    minted = iter([1, 2])
    calls: list = []

    def fake_post(url, files=None, headers=None, timeout=None, **kwargs):
        calls.append((url, files))
        if url.endswith("/listening/start"):
            # The orchestrator mints the next epoch at each wake.
            return _ListeningStart(next(minted))
        return _FakeResp(200)

    monkeypatch.setattr(dispatch.requests, "post", fake_post)
    monkeypatch.setattr(
        capture, "alsa_frames", lambda device, **kwargs: capture.fixture_frames(doubled)
    )
    monkeypatch.setattr(warmup, "start_warmup", lambda cfg_arg: None)
    _silence_cues(monkeypatch)
    monkeypatch.setattr(
        detect_loop, "Model", lambda **kwargs: _TwoWakeModel(second_at=second_at)
    )

    detect_loop.run_loop(cfg)

    # alsa-mode dispatch runs on a daemon thread per turn.
    assert _wait_for(lambda: len(_listen_posts(calls)) >= 2), (
        f"expected two /listen POSTs, got {calls}"
    )
    first, second = (_fields(f) for f in _listen_posts(calls))
    for fields in (first, second):
        assert fields["source"] == "wakeword"
        assert {"capture_ms", "wake_confidence", "wake_model"} <= fields.keys()
    assert first["epoch"] == "1"
    assert second["epoch"] == "2"
    assert int(second["epoch"]) > int(first["epoch"])


class _ListeningStart:
    status_code = 200
    text = ""

    def __init__(self, epoch: int):
        self._epoch = epoch

    def raise_for_status(self):
        pass

    def json(self):
        return {"result": {"paused": False, "listen_token": self._epoch, "epoch": self._epoch}}


# ── failed dispatch ─────────────────────────────────────────────────────────


@pytest.mark.parametrize(
    "outcome, log_fragment",
    [
        (_FakeResp(503, _FOLLOW_UP_BODY), "returned HTTP 503"),
        (requests.Timeout("read timed out"), "read timed out"),
    ],
    ids=["http-5xx", "timeout"],
)
# spec: wake-word-loop/dispatch-failure-is-dropped-not-retried
def test_failed_dispatch_returns_without_reading_a_reply(
    monkeypatch, caplog, outcome, log_fragment
):
    cfg = build_cfg()
    calls: list = []
    monkeypatch.setattr(dispatch.requests, "post", _recording_post(calls, outcome))

    with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
        result = dispatch.dispatch(cfg, b"RIFFwav", confidence=0.9)

    assert result is None, "a failed dispatch never arms a follow-up from its body"
    assert len(_listen_posts(calls)) == 1, "exactly one POST, no retry"
    warnings = [r.getMessage() for r in caplog.records if r.levelno == logging.WARNING]
    assert any(log_fragment in m for m in warnings), (
        f"failure must be logged as a diagnostic, got {warnings}"
    )


@pytest.mark.parametrize(
    "outcome, log_fragment",
    [
        (_FakeResp(503, _FOLLOW_UP_BODY), "returned HTTP 503"),
        (requests.Timeout("read timed out"), "read timed out"),
        (requests.ConnectionError("connection refused"), "connection refused"),
    ],
    ids=["http-5xx", "timeout", "unreachable"],
)
# spec: wake-word-loop/dispatch-failure-is-dropped-not-retried
# spec: wake-word-loop/orchestrator-unreachable-does-not-crash-the-loop
def test_failed_dispatch_is_dropped_and_the_loop_keeps_listening(
    monkeypatch, caplog, tmp_path, outcome, log_fragment
):
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")
    fixture = tmp_path / "two-wakes.wav"
    second_at = _write_twice(RADIO4_WAV, fixture)
    cfg = build_cfg(
        input_mode="fixture",
        fixture_path=fixture,
        confidence=0.5,
        capture_ms=1000,
        vad_no_speech_ms=200,
    )
    calls: list = []
    monkeypatch.setattr(dispatch.requests, "post", _recording_post(calls, outcome))
    _silence_cues(monkeypatch)
    # The second wake fires on the second copy of the utterance, after the
    # first wake's capture and failed dispatch have completed.
    monkeypatch.setattr(
        detect_loop, "Model", lambda **kwargs: _TwoWakeModel(second_at=second_at)
    )

    with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
        detect_loop.run_loop(cfg)

    posts = _listen_posts(calls)
    assert len(posts) == 2, (
        "each wake's WAV is POSTed once (no retry) and the loop goes back to "
        f"listening for the second wake; got {[u for u, _f in calls]}"
    )
    assert all(_fields(f)["source"] == "wakeword" for f in posts)
    failures = [
        r for r in caplog.records
        if r.levelno == logging.WARNING and log_fragment in r.getMessage()
    ]
    assert len(failures) == 2, (
        f"each failed dispatch is logged once as a diagnostic, got "
        f"{[r.getMessage() for r in caplog.records]}"
    )
