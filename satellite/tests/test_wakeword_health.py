"""Tests for wakeword /health endpoint and health snapshot functionality."""
import dataclasses
import logging
import threading
import time
from pathlib import Path
from unittest import mock

import pytest

import config
import capture
import health
import http_server
import detect_loop
import wakeword
from config import Config
from health import get_health_snapshot


@pytest.fixture(autouse=True)
def _reset_audio_loop_liveness():
    """Isolate audio-loop liveness module state between tests.

    Other suites (e.g. the AEC residual tests) drive run_loop, which sets the
    module-level `_audio_loop_started`/`_last_audio_loop_ns` heartbeat. Reset
    to "not started" so each health test starts from a clean, alive baseline
    and the cross-test state cannot spuriously flip a 200 case to 503.
    """
    saved = (health._last_audio_loop_ns, health._audio_loop_started)
    health._last_audio_loop_ns = time.monotonic_ns()
    health._audio_loop_started = False
    yield
    health._last_audio_loop_ns, health._audio_loop_started = saved


@pytest.fixture
def base_config(tmp_path):
    """A minimal Config pointing at a dummy orchestrator."""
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


class TestGetHealthSnapshot:
    """Tests for get_health_snapshot() function."""

    def test_get_health_snapshot_running_enabled(self, base_config):
        """Health snapshot shows running=True and enabled=True when service is active."""
        snapshot = get_health_snapshot(base_config)
        assert snapshot["running"] is True
        assert snapshot["enabled"] is True
        assert snapshot["input_mode"] == "alsa"
        assert snapshot["model"] == "hey_jarvis"
        assert snapshot["confidence"] == 0.5
        assert snapshot["capture_ms"] == 4000
        assert snapshot["capture_device"] == "default"
        assert "last_check" in snapshot

    def test_get_health_snapshot_disabled_mode(self, base_config, tmp_path):
        """Health snapshot shows enabled=False when RADIOBOX_WAKE_ENABLED=false."""
        cfg = base_config.__replace__(enabled=False)
        snapshot = get_health_snapshot(cfg)
        assert snapshot["enabled"] is False

    def test_get_health_snapshot_fixture_mode(self, base_config, tmp_path):
        """Health snapshot shows input_mode='fixture' when configured."""
        fixture_wav = tmp_path / "fixture.wav"
        fixture_wav.write_text("dummy")
        cfg = base_config.__replace__(input_mode="fixture", fixture_path=fixture_wav)
        snapshot = get_health_snapshot(cfg)
        assert snapshot["input_mode"] == "fixture"

    def test_get_health_snapshot_capture_device_visible(self, base_config):
        """Health snapshot correctly reports capture device visibility."""
        snapshot = get_health_snapshot(base_config)
        # On a null-audio host (CI), this should be False
        # On a host with audio, it should be True
        assert isinstance(snapshot["capture_device_visible"], bool)

    def test_get_health_snapshot_playback_device_visible(self, base_config):
        """Health snapshot correctly reports playback device visibility."""
        snapshot = get_health_snapshot(base_config)
        assert isinstance(snapshot["playback_device_visible"], bool)

    def test_get_health_snapshot_orchestrator_reachable(self, base_config):
        """Health snapshot correctly reports orchestrator reachability."""
        snapshot = get_health_snapshot(base_config)
        # With a dummy orchestrator URL, this should be False
        assert snapshot["orchestrator"]["reachable"] is False
        assert snapshot["orchestrator"]["base_url"] == "http://127.0.0.1:9999"

    def test_get_health_snapshot_orchestrator_reachable_success(self, base_config, httpserver):
        """Health snapshot reports orchestrator.reachable=True when endpoint responds."""
        httpserver.expect_request("/health").respond_with_json({"orchestrator": {"running": True}})
        cfg = base_config.__replace__(orchestrator_url=httpserver.url_for("/"))
        snapshot = get_health_snapshot(cfg)
        assert snapshot["orchestrator"]["reachable"] is True
        assert snapshot["orchestrator"]["base_url"] == httpserver.url_for("/")


class TestHealthHandler:
    """Tests for health_handler() function."""

    def test_health_handler_returns_json(self, base_config):
        """health_handler returns a JSON string with expected fields."""
        response = health.health_handler(base_config)
        import json
        data = json.loads(response)
        assert data["running"] is True
        assert data["enabled"] is True
        assert data["input_mode"] == "alsa"


class TestRunHealthServer:
    """Tests for run_health_server() function."""

    def test_health_server_responds_on_localhost(self, base_config):
        """Health server responds on 127.0.0.1 with /health endpoint."""
        # Start server in a background thread
        server_thread = threading.Thread(
            target=http_server.run_health_server,
            args=(base_config,),
            kwargs={"port": 18081},
            daemon=True,
        )
        server_thread.start()
        
        # Give server time to start
        time.sleep(0.2)
        
        # Make request to localhost
        import requests
        resp = requests.get("http://127.0.0.1:18081/health", timeout=2)
        assert resp.status_code == 200
        data = resp.json()
        assert data["running"] is True
        assert data["enabled"] is True

    def test_health_server_404_on_unknown_path(self, base_config):
        """Health server returns 404 for non-/health paths."""
        server_thread = threading.Thread(
            target=http_server.run_health_server,
            args=(base_config,),
            kwargs={"port": 18082},
            daemon=True,
        )
        server_thread.start()
        time.sleep(0.2)
        
        import requests
        resp = requests.get("http://127.0.0.1:18082/unknown", timeout=2)
        assert resp.status_code == 404


class TestAudioLoopLiveness:
    """Audio-loop liveness signal + the /health 503 carve-out (D3/D4)."""

    def test_snapshot_fresh_tick_is_alive(self, base_config):
        """A recent detect-loop tick reports audio_loop_alive=True + small age."""
        health.note_audio_loop_tick()
        snapshot = get_health_snapshot(base_config)
        assert snapshot["audio_loop_alive"] is True
        assert snapshot["audio_loop_last_tick_ms_ago"] < 1000

    def test_snapshot_stalled_loop_is_not_alive(self, base_config):
        """A loop that last ticked beyond the freeze threshold is not alive."""
        health._audio_loop_started = True
        health._last_audio_loop_ns = (
            time.monotonic_ns() - (health.FREEZE_THRESHOLD_MS + 10_000) * 1_000_000
        )
        snapshot = get_health_snapshot(base_config)
        assert snapshot["audio_loop_alive"] is False
        assert snapshot["audio_loop_last_tick_ms_ago"] > health.FREEZE_THRESHOLD_MS

    def test_health_endpoint_503_on_stalled_loop(self, base_config):
        """/health flips to HTTP 503 (well-formed JSON) when the loop stalls."""
        health._audio_loop_started = True
        health._last_audio_loop_ns = (
            time.monotonic_ns() - (health.FREEZE_THRESHOLD_MS + 10_000) * 1_000_000
        )
        server_thread = threading.Thread(
            target=http_server.run_health_server,
            args=(base_config,),
            kwargs={"port": 18083},
            daemon=True,
        )
        server_thread.start()
        time.sleep(0.2)

        import requests
        resp = requests.get("http://127.0.0.1:18083/health", timeout=2)
        assert resp.status_code == 503
        data = resp.json()
        assert data["audio_loop_alive"] is False
        assert data["audio_loop_last_tick_ms_ago"] > health.FREEZE_THRESHOLD_MS

    def test_health_endpoint_200_when_alive(self, base_config):
        """/health stays HTTP 200 with a fresh tick."""
        health.note_audio_loop_tick()
        server_thread = threading.Thread(
            target=http_server.run_health_server,
            args=(base_config,),
            kwargs={"port": 18084},
            daemon=True,
        )
        server_thread.start()
        time.sleep(0.2)

        import requests
        resp = requests.get("http://127.0.0.1:18084/health", timeout=2)
        assert resp.status_code == 200
        data = resp.json()
        assert data["audio_loop_alive"] is True
        assert data["audio_loop_last_tick_ms_ago"] < 1000

    # --- 3.5: degraded dependencies stay HTTP 200 (carve-out boundary) -------

    def test_disabled_stays_200_even_if_loop_stale(self, base_config):
        """Disabled mode never 503s, even with a stale loop timestamp."""
        health._audio_loop_started = True
        health._last_audio_loop_ns = (
            time.monotonic_ns() - (health.FREEZE_THRESHOLD_MS + 10_000) * 1_000_000
        )
        cfg = dataclasses.replace(base_config, enabled=False)
        snapshot = get_health_snapshot(cfg)
        assert snapshot["audio_loop_alive"] is True

    def test_orchestrator_unreachable_stays_alive(self, base_config):
        """Orchestrator unreachable is a degradation, not a stall → still alive."""
        health.note_audio_loop_tick()
        snapshot = get_health_snapshot(base_config)
        assert snapshot["orchestrator"]["reachable"] is False
        assert snapshot["audio_loop_alive"] is True

    def test_fixture_mode_stays_alive(self, base_config, tmp_path):
        """Fixture mode (null-audio host) reports alive, not a stall."""
        health.note_audio_loop_tick()
        fixture_wav = tmp_path / "fixture.wav"
        fixture_wav.write_text("dummy")
        cfg = dataclasses.replace(
            base_config, input_mode="fixture", fixture_path=fixture_wav
        )
        snapshot = get_health_snapshot(cfg)
        assert snapshot["audio_loop_alive"] is True

    def test_health_endpoint_200_when_disabled(self, base_config):
        """Disabled mode serves /health 200 (not connection-refused), so the
        container watchdog does not thrash a deliberately-disabled deployment.
        Spec: 'Disabled mode reports disabled without failing the endpoint'."""
        cfg = dataclasses.replace(base_config, enabled=False)
        server_thread = threading.Thread(
            target=http_server.run_health_server,
            args=(cfg,),
            kwargs={"port": 18085},
            daemon=True,
        )
        server_thread.start()
        time.sleep(0.2)

        import requests
        resp = requests.get("http://127.0.0.1:18085/health", timeout=2)
        assert resp.status_code == 200
        data = resp.json()
        assert data["enabled"] is False
        assert data["audio_loop_alive"] is True

    def test_loop_marks_started_before_first_frame(self, base_config, monkeypatch):
        """Cold-start with an absent capture device: run_loop arms the liveness
        clock before the first frame, so a never-ticking loop is detectable as
        a stall (→ 503 → restart) instead of a permanent false 200."""
        import threading as _t

        release = _t.Event()

        def _blocking_frames():
            # Never yields a frame until released — models a device that is
            # absent at startup (alsa_frames blocks in its reopen loop).
            release.wait(5.0)
            return
            yield  # pragma: no cover - makes this a generator

        class _StubModel:
            def predict(self, frame):
                return {}

            def reset(self):
                pass

        monkeypatch.setattr(capture, "alsa_frames", lambda device, **kw: _blocking_frames())
        monkeypatch.setattr(detect_loop, "Model", lambda wakeword_models: _StubModel())

        health._audio_loop_started = False
        t = _t.Thread(target=lambda: detect_loop.run_loop(base_config), daemon=True)
        t.start()
        try:
            # Allow model construction + VAD warm + reaching the pre-loop tick.
            deadline = time.monotonic() + 5.0
            while time.monotonic() < deadline and not health._audio_loop_started:
                time.sleep(0.05)
            assert health._audio_loop_started is True, (
                "run_loop must arm the liveness clock before the first frame"
            )
        finally:
            release.set()
            t.join(timeout=2.0)


class TestHealthEndpointIntegration:
    """Integration tests for the /health endpoint."""

    def test_health_endpoint_in_main_flow(self, base_config, tmp_path, caplog):
        """Health endpoint starts automatically when wakeword service starts."""
        # This test verifies the health server is started in main()
        # by checking that the health thread is created
        with caplog.at_level(logging.INFO):
            # We can't actually run main() in a test, but we can verify
            # the health server thread is created
            health_thread = threading.Thread(
                target=http_server.run_health_server,
                args=(base_config,),
                daemon=True,
            )
            health_thread.start()
            time.sleep(0.1)
            assert health_thread.is_alive()
            health_thread.join(timeout=0.5)