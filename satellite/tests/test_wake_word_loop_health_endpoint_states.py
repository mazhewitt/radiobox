"""wake-word-loop: the loopback /health endpoint in each runtime state.

Drives the real ``http_server.run_health_server`` over HTTP on an ephemeral
port, with the audio-device enumeration (``sounddevice.query_devices``)
replaced by a fake so each test chooses what the host exposes.
"""
import socket
import sys
import threading
import time
import types

import pytest
import requests

import health
import http_server
from tests.conftest import build_cfg

_DEADLINE_S = 10.0


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def _unreachable_url() -> str:
    # A loopback port nothing listens on: connections are refused at once.
    return f"http://127.0.0.1:{_free_port()}"


def _fake_sounddevice(monkeypatch, devices):
    module = types.ModuleType("sounddevice")
    module.query_devices = lambda: list(devices)
    monkeypatch.setitem(sys.modules, "sounddevice", module)


def _start_server(cfg) -> int:
    port = _free_port()
    threading.Thread(
        target=http_server.run_health_server,
        args=(cfg,),
        kwargs={"port": port},
        daemon=True,
    ).start()
    deadline = time.monotonic() + _DEADLINE_S
    while True:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.5):
                return port
        except OSError:
            if time.monotonic() > deadline:
                raise AssertionError(f"health server never listened on {port}")
            threading.Event().wait(0.02)


def _get_health(port: int) -> requests.Response:
    return requests.get(f"http://127.0.0.1:{port}/health", timeout=5)


_CAPTURE_DEV = {"name": "mic", "max_input_channels": 2, "max_output_channels": 0}
_PLAYBACK_DEV = {"name": "dac", "max_input_channels": 0, "max_output_channels": 2}


# spec: wake-word-loop/alsa-mode-reports-healthy-local-readiness
def test_alsa_mode_health_reports_ready_devices_and_reachable_orchestrator(
    monkeypatch, httpserver
):
    _fake_sounddevice(monkeypatch, [_CAPTURE_DEV, _PLAYBACK_DEV])
    httpserver.expect_request("/health").respond_with_json({"ok": True})
    base_url = httpserver.url_for("").rstrip("/")
    cfg = build_cfg(enabled=True, input_mode="alsa", orchestrator_url=base_url)
    # The liveness globals are restored after the test; tick as a running loop would.
    monkeypatch.setattr(health, "_last_audio_loop_ns", health._last_audio_loop_ns)
    monkeypatch.setattr(health, "_audio_loop_started", health._audio_loop_started)
    health.note_audio_loop_tick()

    resp = _get_health(_start_server(cfg))

    assert resp.status_code == 200
    body = resp.json()
    assert body["enabled"] is True
    assert body["input_mode"] == "alsa"
    assert body["capture_device_visible"] is True
    assert body["playback_device_visible"] is True
    assert body["orchestrator"]["reachable"] is True
    for field in ("capture_ms", "vad_tail_ms", "vad_no_speech_ms"):
        assert type(body[field]) is int, field
    assert body["audio_loop_alive"] is True
    assert type(body["audio_loop_last_tick_ms_ago"]) is int
    assert 0 <= body["audio_loop_last_tick_ms_ago"] < 5000


# spec: wake-word-loop/disabled-mode-reports-disabled-without-failing-the-endpoint
def test_disabled_mode_health_is_200_running_without_any_capture_device(monkeypatch):
    _fake_sounddevice(monkeypatch, [])
    cfg = build_cfg(enabled=False, orchestrator_url=_unreachable_url())

    resp = _get_health(_start_server(cfg))

    assert resp.status_code == 200
    body = resp.json()
    assert body["enabled"] is False
    assert body["running"] is True
    assert body["capture_device_visible"] is False


# spec: wake-word-loop/fixture-mode-on-a-null-audio-host-remains-observable
def test_fixture_mode_on_null_audio_host_health_reports_no_devices_and_base_url(
    monkeypatch, tmp_path
):
    _fake_sounddevice(monkeypatch, [])
    fixture_wav = tmp_path / "fixture.wav"
    fixture_wav.write_bytes(b"")
    base_url = _unreachable_url()
    cfg = build_cfg(input_mode="fixture", fixture_path=fixture_wav, orchestrator_url=base_url)

    resp = _get_health(_start_server(cfg))

    assert resp.status_code == 200
    body = resp.json()
    assert body["input_mode"] == "fixture"
    assert body["capture_device_visible"] is False
    assert body["playback_device_visible"] is False
    assert body["orchestrator"]["base_url"] == base_url


def _lan_address():
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            sock.connect(("192.0.2.1", 9))  # TEST-NET-1: no packet is sent
            addr = sock.getsockname()[0]
    except OSError:
        return None
    return None if addr.startswith("127.") or addr == "0.0.0.0" else addr


# spec: wake-word-loop/wakeword-health-is-reachable-locally-but-not-from-the-lan
def test_health_endpoint_answers_on_loopback_but_refuses_the_lan_address(monkeypatch):
    _fake_sounddevice(monkeypatch, [])
    lan = _lan_address()
    if lan is None:
        pytest.skip("host has no non-loopback IPv4 address")
    cfg = build_cfg(orchestrator_url=_unreachable_url())
    port = _start_server(cfg)

    assert _get_health(port).status_code == 200
    with pytest.raises(requests.ConnectionError):
        requests.get(f"http://{lan}:{port}/health", timeout=3)


# spec: wake-word-loop/orchestrator-unreachable-is-reported-as-degradation-not-process-failure
@pytest.mark.parametrize("stalled", [False, True], ids=["live_loop", "stalled_loop"])
def test_unreachable_orchestrator_is_200_degraded_with_a_diagnostic(monkeypatch, stalled):
    _fake_sounddevice(monkeypatch, [_CAPTURE_DEV, _PLAYBACK_DEV])
    cfg = build_cfg(enabled=True, input_mode="alsa", orchestrator_url=_unreachable_url())
    monkeypatch.setattr(health, "_last_audio_loop_ns", health._last_audio_loop_ns)
    monkeypatch.setattr(health, "_audio_loop_started", health._audio_loop_started)
    health.note_audio_loop_tick()
    if stalled:
        stale_ns = (health.FREEZE_THRESHOLD_MS + 5000) * 1_000_000
        monkeypatch.setattr(health, "_last_audio_loop_ns", time.monotonic_ns() - stale_ns)

    resp = _get_health(_start_server(cfg))

    body = resp.json()
    assert body["running"] is True
    assert body["orchestrator"]["reachable"] is False
    assert body["orchestrator"]["error"] == "ConnectionError"
    if stalled:
        # The unreachable diagnostic must not displace the stall reason.
        assert resp.status_code == 503
        assert body["audio_loop_alive"] is False
        assert body["reason"] == "audio_loop_stalled"
    else:
        assert resp.status_code == 200
        assert body["audio_loop_alive"] is True


def test_reachable_orchestrator_carries_no_error_diagnostic(monkeypatch, httpserver):
    _fake_sounddevice(monkeypatch, [])
    httpserver.expect_request("/health").respond_with_json({"ok": True})
    cfg = build_cfg(enabled=True, orchestrator_url=httpserver.url_for("").rstrip("/"))

    body = health.get_health_snapshot(cfg)

    assert body["orchestrator"]["reachable"] is True
    assert "error" not in body["orchestrator"]
    assert "reason" not in body
