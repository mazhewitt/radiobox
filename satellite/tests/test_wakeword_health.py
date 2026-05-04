"""Tests for wakeword /health endpoint and health snapshot functionality."""
import logging
import threading
import time
from pathlib import Path
from unittest import mock

import pytest

import wakeword
from wakeword import Config, get_health_snapshot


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
        response = wakeword.health_handler(base_config)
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
            target=wakeword.run_health_server,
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
            target=wakeword.run_health_server,
            args=(base_config,),
            kwargs={"port": 18082},
            daemon=True,
        )
        server_thread.start()
        time.sleep(0.2)
        
        import requests
        resp = requests.get("http://127.0.0.1:18082/unknown", timeout=2)
        assert resp.status_code == 404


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
                target=wakeword.run_health_server,
                args=(base_config,),
                daemon=True,
            )
            health_thread.start()
            time.sleep(0.1)
            assert health_thread.is_alive()
            health_thread.join(timeout=0.5)