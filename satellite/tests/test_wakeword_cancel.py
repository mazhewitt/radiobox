"""Tests for the satellite-side `/listening/cancel` POST.

Per the `playback-intent-state-machine` change, the satellite is expected
to release the orchestrator's listen-window duck whenever the wake-loop
decision tree concludes without dispatching `/listen`. There are two
no-dispatch paths:

  1. After-boop no-speech (`wake.no_speech_after_boop` log line) — second
     VAD window also no-speeches.
  2. First-window no-speech with the late-boop suppressed (missing boop
     asset) — second window is skipped entirely.

The cancel POST is fire-and-forget with a short timeout; failures (404,
timeout, transport) are logged at WARN and the wake loop continues.
"""
from __future__ import annotations

import logging
from pathlib import Path
from typing import Any

import numpy as np
import pytest
import requests

import canned
import capture
import ack
import dispatch
import detect_loop
import wakeword
from config import Config
from tests.conftest import build_cfg


def _alsa_cfg() -> Config:
    return build_cfg(
        capture_ms=1000,
        vad_no_speech_ms=200,
    )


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


class _StartResponseWithToken:
    """Fake `/listening/start` response that carries a `listen_token` in
    the envelope's `result` field — mirroring the real orchestrator's
    shape so the satellite captures the value."""

    status_code = 200
    text = "ok"

    def __init__(self, token: int):
        self._token = token

    def raise_for_status(self):
        return None

    def json(self):
        return {"result": {"paused": True, "listen_token": self._token}}


class _CancelOkResponse:
    status_code = 200
    text = "ok"

    def raise_for_status(self):
        return None


class _CancelNotFoundResponse:
    """404 from an older orchestrator that hasn't shipped the cancel
    endpoint yet. The satellite must log + continue, never crash."""

    status_code = 404
    text = "not found"

    def raise_for_status(self):
        raise requests.HTTPError("404 not found")


def test_after_boop_no_speech_posts_cancel_with_captured_token(monkeypatch):
    """The terminal "we gave up after the boop" branch must POST
    `/listening/cancel` to release the orchestrator's duck."""
    cfg = _alsa_cfg()
    silence_frames = [
        np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(60)
    ]
    posts: list[tuple[str, dict[str, Any]]] = []

    def fake_post(url, *, json=None, timeout=None, **_):
        # The fake start response surfaces a token; the cancel POST is
        # expected to echo it back.
        if url.endswith("/listening/start"):
            posts.append((url, {}))
            return _StartResponseWithToken(token=42)
        if url.endswith("/listening/cancel"):
            posts.append((url, dict(json or {})))
            return _CancelOkResponse()
        raise AssertionError(f"unexpected URL {url}")

    def fake_play_late_boop():
        pass

    def fake_play_tick(cfg_arg):
        pass

    def fake_schedule(grace_ms, turn_id=""):
        pass

    def fake_dispatch_async(*args, **kwargs):
        raise AssertionError("dispatch must not fire on no-speech-after-boop")

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: iter(silence_frames))
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(canned, "play_late_boop", fake_play_late_boop)
        m.setattr(ack, "play_tick", fake_play_tick)
        m.setattr(ack, "schedule_deferred_ack", fake_schedule)
        m.setattr(dispatch, "dispatch_async", fake_dispatch_async)
        m.setattr(wakeword.time, "sleep", lambda _s: None)
        # Boop asset present so the second window runs and we hit the
        # `wake.no_speech_after_boop` branch.
        m.setattr(
            canned, "_CANNED_BY_ID", {"boop": Path("/tmp/fake-boop.wav")}
        )
        detect_loop.run_loop(cfg)

    cancels = [p for p in posts if p[0].endswith("/listening/cancel")]
    assert len(cancels) == 1, f"expected exactly one cancel POST; posts={posts}"
    assert cancels[0][1] == {"token": 42}, (
        f"cancel must carry the captured token; body={cancels[0][1]}"
    )


def test_first_window_no_speech_with_boop_suppressed_posts_cancel(monkeypatch):
    """When the boop manifest entry is missing, the second VAD window is
    suppressed and the satellite POSTs `/listening/cancel` immediately on
    the first-window bail."""
    cfg = _alsa_cfg()
    silence_frames = [
        np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(30)
    ]
    posts: list[tuple[str, dict[str, Any]]] = []

    def fake_post(url, *, json=None, timeout=None, **_):
        if url.endswith("/listening/start"):
            posts.append((url, {}))
            return _StartResponseWithToken(token=7)
        if url.endswith("/listening/cancel"):
            posts.append((url, dict(json or {})))
            return _CancelOkResponse()
        raise AssertionError(f"unexpected URL {url}")

    boop_calls: list[None] = []

    def fake_play_late_boop():
        boop_calls.append(None)

    def fake_play_tick(cfg_arg):
        pass

    def fake_schedule(grace_ms, turn_id=""):
        pass

    def fake_dispatch_async(*args, **kwargs):
        raise AssertionError("dispatch must not fire on no-speech bail")

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: iter(silence_frames))
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(canned, "play_late_boop", fake_play_late_boop)
        m.setattr(ack, "play_tick", fake_play_tick)
        m.setattr(ack, "schedule_deferred_ack", fake_schedule)
        m.setattr(dispatch, "dispatch_async", fake_dispatch_async)
        m.setattr(wakeword.time, "sleep", lambda _s: None)
        # Boop manifest empty — late_boop_available() returns False, so
        # the satellite must cancel + skip the second window.
        m.setattr(canned, "_CANNED_BY_ID", {})
        detect_loop.run_loop(cfg)

    cancels = [p for p in posts if p[0].endswith("/listening/cancel")]
    assert len(cancels) == 1, (
        f"expected exactly one cancel POST on the boop-suppressed path; "
        f"posts={posts}"
    )
    assert cancels[0][1] == {"token": 7}
    assert boop_calls == [], (
        "play_late_boop must NOT fire when the second window is skipped "
        "(would be no-op anyway, but the suppressed path bypasses it)"
    )


# spec: wake-word-loop/missing-boop-asset-degrades-gracefully
def test_first_window_bail_with_boop_missing_warns_once_per_process(
    monkeypatch, caplog
):
    """Boop absent from the manifest: the first-window no-speech bail logs a
    WARN naming the missing boop asset — once per process, not per bail —
    and still cancels the listen window without opening a second one."""
    cfg = _alsa_cfg()
    posts: list[str] = []

    def fake_post(url, *, json=None, timeout=None, **_):
        posts.append(url)
        if url.endswith("/listening/start"):
            return _StartResponseWithToken(token=7)
        if url.endswith("/listening/cancel"):
            return _CancelOkResponse()
        raise AssertionError(f"unexpected URL {url}")

    def fake_dispatch_async(*args, **kwargs):
        raise AssertionError("dispatch must not fire on no-speech bail")

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(ack, "play_tick", lambda _cfg: None)
        m.setattr(ack, "schedule_deferred_ack", lambda _ms, turn_id="": None)
        m.setattr(dispatch, "dispatch_async", fake_dispatch_async)
        m.setattr(wakeword.time, "sleep", lambda _s: None)
        m.setattr(canned, "_CANNED_BY_ID", {})
        with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
            for _ in range(2):
                frames = [
                    np.zeros(capture.FRAME_SAMPLES, dtype=np.int16)
                    for _ in range(30)
                ]
                m.setattr(
                    capture, "alsa_frames",
                    lambda device, _f=frames, **kwargs: iter(_f),
                )
                detect_loop.run_loop(cfg)

    boop_warns = [
        r for r in caplog.records
        if r.levelno == logging.WARNING and "boop" in r.getMessage().lower()
    ]
    assert len(boop_warns) == 1, (
        f"expected exactly one missing-boop WARN across two bails; "
        f"got {[r.getMessage() for r in caplog.records]}"
    )
    cancels = [p for p in posts if p.endswith("/listening/cancel")]
    assert len(cancels) == 2, f"each bail must cancel; posts={posts}"


def test_cancel_404_is_logged_at_warn_and_loop_continues(monkeypatch, caplog):
    """Older orchestrator without the cancel endpoint: satellite must log
    `listening_cancel_failed` at WARN and return to the wake-listening
    state without crashing."""
    cfg = _alsa_cfg()
    silence_frames = [
        np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(60)
    ]

    def fake_post(url, **kwargs):
        if url.endswith("/listening/start"):
            return _StartResponseWithToken(token=99)
        if url.endswith("/listening/cancel"):
            return _CancelNotFoundResponse()
        raise AssertionError(f"unexpected URL {url}")

    def fake_play_late_boop():
        pass

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: iter(silence_frames))
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(canned, "play_late_boop", fake_play_late_boop)
        m.setattr(ack, "play_tick", lambda _cfg: None)
        m.setattr(ack, "schedule_deferred_ack", lambda _ms, turn_id="": None)
        m.setattr(dispatch, "dispatch_async", lambda *a, **k: None)
        m.setattr(wakeword.time, "sleep", lambda _s: None)
        m.setattr(
            canned, "_CANNED_BY_ID", {"boop": Path("/tmp/fake-boop.wav")}
        )
        with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
            detect_loop.run_loop(cfg)

    assert any(
        "listening_cancel_failed" in record.message for record in caplog.records
    ), (
        f"expected a WARN containing `listening_cancel_failed`; "
        f"got {[r.message for r in caplog.records]}"
    )


def test_post_listening_cancel_helper_returns_true_on_2xx(monkeypatch):
    """Direct unit test of the helper: 2xx returns True, no exception."""
    cfg = _alsa_cfg()
    captured: dict[str, Any] = {}

    def fake_post(url, *, json=None, timeout=None, **_):
        captured["url"] = url
        captured["json"] = dict(json or {})
        captured["timeout"] = timeout
        return _CancelOkResponse()

    with monkeypatch.context() as m:
        m.setattr(dispatch.requests, "post", fake_post)
        ok = dispatch.post_listening_cancel(cfg, token=123)

    assert ok is True
    assert captured["url"] == "http://127.0.0.1:9999/listening/cancel"
    assert captured["json"] == {"token": 123}
    assert captured["timeout"] == cfg.listening_cancel_timeout_s


def test_post_listening_cancel_helper_omits_token_when_none(monkeypatch):
    """When the satellite never captured a token (back-compat with older
    orchestrator builds), the POST body must be `{}` so the orchestrator
    treats the cancel as referring to the current window."""
    cfg = _alsa_cfg()
    captured: dict[str, Any] = {}

    def fake_post(url, *, json=None, timeout=None, **_):
        captured["json"] = dict(json or {})
        return _CancelOkResponse()

    with monkeypatch.context() as m:
        m.setattr(dispatch.requests, "post", fake_post)
        ok = dispatch.post_listening_cancel(cfg, token=None)

    assert ok is True
    assert captured["json"] == {}


def test_post_listening_cancel_helper_returns_false_on_http_error(monkeypatch):
    """4xx/5xx surfaces as False and a WARN log; no raise."""
    cfg = _alsa_cfg()

    def fake_post(url, **kwargs):
        return _CancelNotFoundResponse()

    with monkeypatch.context() as m:
        m.setattr(dispatch.requests, "post", fake_post)
        ok = dispatch.post_listening_cancel(cfg, token=1)

    assert ok is False


def test_post_listening_cancel_helper_returns_false_on_timeout(monkeypatch):
    """Transport errors (timeout, refused) also return False."""
    cfg = _alsa_cfg()

    def fake_post(url, **kwargs):
        raise requests.Timeout("simulated")

    with monkeypatch.context() as m:
        m.setattr(dispatch.requests, "post", fake_post)
        ok = dispatch.post_listening_cancel(cfg, token=1)

    assert ok is False
