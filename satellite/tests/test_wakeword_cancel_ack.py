"""Tests for the satellite's loopback `POST /cancel-ack` endpoint.

The endpoint exists so the orchestrator can suppress the deferred speech
ack when the answer will be Piper-rendered prose (i.e. does NOT route
through the satellite). See
`openspec/changes/cancel-deferred-ack-on-piper-fallback/` for the design.

Contract:
- Returns 202 unconditionally (idempotent no-op when nothing is armed).
- Empty body accepted; any body ignored.
- Reuses `cancel_pending_ack("orchestrator_speech")`.
- INFO logs `ack.cancelled_by_orchestrator_speech` when the cancel
  arrived before the timer fired (i.e. an ack was actually suppressed).
"""
from __future__ import annotations

import logging
import threading
import time

import pytest
import requests

import audio_playback
import canned
import config
import wakeword
from config import Config


@pytest.fixture
def base_config():
    return Config(
        enabled=True,
        input_mode="alsa",
        capture_device="default",
        fixture_path=None,
        model_name="hey_jarvis",
        confidence=0.5,
        capture_ms=4000,
        orchestrator_url="http://127.0.0.1:9999",
        request_timeout_s=30,
        listening_start_timeout_s=0.5,
    )


def _start_server(base_config, port):
    t = threading.Thread(
        target=wakeword.run_health_server,
        args=(base_config,),
        kwargs={"port": port},
        daemon=True,
    )
    t.start()
    time.sleep(0.2)
    return t


@pytest.fixture(autouse=True)
def _reset_pending_ack():
    """Make sure no stale timer leaks across tests."""
    yield
    with wakeword._pending_ack_lock:
        timer = wakeword._pending_ack_timer
        if timer is not None:
            timer.cancel()
        wakeword._pending_ack_timer = None
        wakeword._pending_ack_fire_ts = None
        wakeword._pending_ack_turn_id = ""


def test_cancel_ack_with_armed_timer_returns_202_and_logs(base_config, caplog, monkeypatch, tmp_path):
    """Task 1.1 — armed timer: 202 + cancel_pending_ack invoked with
    reason `orchestrator_speech` + INFO log `ack.cancelled_by_orchestrator_speech`."""
    _start_server(base_config, 18201)

    # schedule_deferred_ack is a no-op when _ACK_PATHS is empty; populate
    # it with a sentinel path so the timer actually arms. The timer never
    # fires (60s grace) so the dummy path is never opened.
    fake_ack = tmp_path / "fake_ack.wav"
    fake_ack.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(canned, "_ACK_PATHS", [fake_ack])

    # Arm a timer that will never fire (very long grace) so we can verify
    # cancellation happened pre-fire.
    wakeword.schedule_deferred_ack(60_000, turn_id="turn-armed")
    with wakeword._pending_ack_lock:
        assert wakeword._pending_ack_timer is not None, "precondition: timer armed"

    with caplog.at_level(logging.INFO, logger="radiobox.wakeword"):
        resp = requests.post("http://127.0.0.1:18201/cancel-ack", timeout=2)

    assert resp.status_code == 202
    # Body is intentionally empty (no payload contract).
    assert resp.content == b""

    with wakeword._pending_ack_lock:
        assert wakeword._pending_ack_timer is None, (
            "cancel-ack endpoint must clear the pending timer"
        )

    assert any(
        "ack.cancelled_by_orchestrator_speech" in record.message
        for record in caplog.records
    ), (
        "expected an INFO log `ack.cancelled_by_orchestrator_speech`; "
        f"got {[r.message for r in caplog.records]}"
    )


def test_cancel_ack_with_no_armed_timer_returns_202_no_side_effects(base_config, caplog):
    """Task 1.2 — no armed timer: 202 + no error log + no side effects."""
    _start_server(base_config, 18202)

    with wakeword._pending_ack_lock:
        assert wakeword._pending_ack_timer is None, "precondition: no timer"

    with caplog.at_level(logging.DEBUG, logger="radiobox.wakeword"):
        resp = requests.post("http://127.0.0.1:18202/cancel-ack", timeout=2)

    assert resp.status_code == 202
    assert resp.content == b""

    # No errors / warnings of any kind on the idempotent no-op path.
    bad = [
        r for r in caplog.records
        if r.levelno >= logging.WARNING and r.name == "radiobox.wakeword"
    ]
    assert bad == [], f"no WARN+ log expected on no-op cancel; got {[(r.levelname, r.message) for r in bad]}"

    # The cancelled_by_orchestrator_speech event should also be absent —
    # there was nothing to cancel.
    assert not any(
        "ack.cancelled_by_orchestrator_speech" in r.message for r in caplog.records
    ), "no cancellation event should be logged when no timer was armed"


def test_cancel_ack_ignores_request_body(base_config):
    """Endpoint accepts any body (or none) and still returns 202."""
    _start_server(base_config, 18203)

    resp_empty = requests.post("http://127.0.0.1:18203/cancel-ack", timeout=2)
    assert resp_empty.status_code == 202

    resp_garbage = requests.post(
        "http://127.0.0.1:18203/cancel-ack",
        data=b"\x00not json at all\xff",
        timeout=2,
    )
    assert resp_garbage.status_code == 202


def test_cancel_ack_mid_playback_returns_202_and_does_not_interrupt(
    base_config, monkeypatch, tmp_path
):
    """Spec scenario `Cancel-ack while ack is mid-playback does not interrupt`:
    once the ack timer has fired and playback is in flight, the cancel
    endpoint MUST return 202 without stopping the ack."""
    _start_server(base_config, 18205)

    fake_ack = tmp_path / "fake_ack.wav"
    fake_ack.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(canned, "_ACK_PATHS", [fake_ack])

    # Replace the WAV-playing call with a slow blocking sleep so we can
    # observe "mid-playback" deterministically. The sleep simulates the
    # ack WAV; we POST /cancel-ack during it and assert the sleep is NOT
    # interrupted.
    play_started = threading.Event()
    play_finished = threading.Event()

    def slow_play(path):
        play_started.set()
        time.sleep(0.8)
        play_finished.set()

    monkeypatch.setattr(audio_playback, "_play_wav_blocking", slow_play)

    # Tiny grace so the timer fires almost immediately.
    wakeword.schedule_deferred_ack(20, turn_id="turn-midplay")
    # Wait for playback to begin (the fire branch updates _pending_ack_fire_ts).
    assert play_started.wait(timeout=2.0), "ack playback never started"

    t_cancel = time.monotonic()
    resp = requests.post("http://127.0.0.1:18205/cancel-ack", timeout=2)
    assert resp.status_code == 202

    # The cancel must NOT interrupt the in-flight playback — the thread
    # should still be sleeping out the remainder of the 0.8 s budget.
    assert not play_finished.is_set(), (
        "cancel-ack must not interrupt mid-playback ack"
    )

    # Let the playback finish, then sanity-check timing: it took at
    # least most of the budget after the cancel was issued.
    assert play_finished.wait(timeout=2.0), "ack playback never finished"
    elapsed_after_cancel = time.monotonic() - t_cancel
    assert elapsed_after_cancel >= 0.3, (
        f"playback was suspiciously short after cancel ({elapsed_after_cancel:.3f}s); "
        "may indicate interruption"
    )


def test_cancel_ack_route_lives_on_same_app_as_play_canned(base_config):
    """Task 1.4 — both routes share the loopback HTTP server.

    Hits the same port that serves /play-canned and verifies the cancel
    route is registered there (no separate server / port). If /cancel-ack
    were missing or on a different app, this would 404 or refuse.
    """
    _start_server(base_config, 18204)

    # /play-canned/<id> exists today; /cancel-ack must live on the same
    # listener.
    resp_canned = requests.post(
        "http://127.0.0.1:18204/play-canned/__definitely_unknown__",
        timeout=2,
    )
    # Either 404 (manifest has entries, id unknown) or 503 (manifest
    # empty in this test environment) — both prove the route is wired.
    assert resp_canned.status_code in (404, 503)

    resp_cancel = requests.post(
        "http://127.0.0.1:18204/cancel-ack",
        timeout=2,
    )
    assert resp_cancel.status_code == 202
