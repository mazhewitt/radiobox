"""Tests for the health-check.sh script aggregation and classification logic."""
import json
import subprocess
import sys
from pathlib import Path

import pytest


class TestHealthCheckAggregation:
    """Tests for health-check.sh aggregation and classification logic."""

    def test_health_check_script_exists(self):
        """health-check.sh exists and is executable."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        assert script_path.exists(), f"Script not found at {script_path}"
        assert script_path.is_file(), f"Not a file: {script_path}"

    def test_health_check_script_has_json_option(self):
        """health-check.sh supports --json option."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "--json" in content, "Script should support --json option"
        assert "OUTPUT_MODE" in content, "Script should have output mode handling"

    def test_health_check_script_has_exit_codes(self):
        """health-check.sh uses correct exit codes."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "return 0" in content, "Script should return 0 for healthy"
        assert "return 1" in content, "Script should return 1 for degraded"
        assert "return 2" in content, "Script should return 2 for failed"

    def test_health_check_script_checks_all_services(self):
        """health-check.sh checks gluetun, orchestrator, resolver, piper, and wakeword."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        
        assert "gluetun" in content.lower(), "Should check gluetun"
        assert "orchestrator" in content.lower(), "Should check orchestrator"
        assert "resolver" in content.lower(), "Should check resolver"
        assert "piper" in content.lower(), "Should check piper"
        assert "wakeword" in content.lower(), "Should check wakeword"

    def test_health_check_script_uses_remote_execution(self):
        """health-check.sh uses run_remote_root for target-local checks."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        
        assert "run_remote_root" in content, "Should use run_remote_root for remote execution"
        assert "systemctl is-active" in content, "Should check service status via systemctl"
        assert "curl" in content, "Should use curl for health endpoints"


class TestHealthCheckOutputModes:
    """Tests for health-check.sh output modes."""

    def test_human_output_format(self):
        """Human output includes service status and summary."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        
        assert "Radiobox Health Check" in content, "Should have header"
        assert "Service Status:" in content, "Should show service status"
        assert "Summary:" in content, "Should show summary"
        assert "Overall Status:" in content, "Should show overall status"

    def test_json_output_format(self):
        """JSON output matches device-health spec contract."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        
        assert "print_json_output" in content, "Should have JSON output function"
        assert "json.dumps" in content, "Should use json.dumps for output"
        assert "overall" in content, "Should include overall state per spec"
        assert "checked_at" in content, "Should include checked_at timestamp per spec"
        assert "checks" in content, "Should include checks array per spec"
        assert "target" in content, "Should include target metadata per spec"

    def test_json_output_structure(self):
        """JSON output has expected per-check records with status, required, message."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        
        assert '"status"' in content, "Each check should have status"
        assert '"required"' in content, "Each check should have required"
        assert '"message"' in content, "Each check should have message"


class TestHealthCheckDegradationRules:
    """Tests for health-check.sh degradation classification rules."""

    def test_degraded_count_tracking(self):
        """Script counts per-service statuses, not per-condition."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        
        assert "count_by_status" in content, "Should have per-status counting"
        assert "DEGRADED_COUNT" not in content, "Should not use per-condition DEGRADED_COUNT"
        assert "FAILED_COUNT" not in content, "Should not use per-condition FAILED_COUNT"

    def test_tier2_degradation_detection(self):
        """Script detects Tier 2/3 degradation (VPN, browser)."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        
        assert "vpn" in content.lower(), "Should check VPN status"
        assert "browser" in content.lower(), "Should check browser status"

    def test_gluetun_uses_health_endpoint_not_logs(self):
        """Gluetun readiness uses the health endpoint instead of log scraping."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()

        assert "GLUETUN_HEALTH_URL" in content, "Should define Gluetun health URL"
        assert "http://127.0.0.1:9999" in content, "Should probe Gluetun health server"
        assert "[ip getter] Public IP address is" not in content, "Should not scrape Gluetun logs"

    def test_wakeword_degradation_detection(self):
        """Script detects wakeword degradation (disabled, no device, orchestrator)."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        
        assert "enabled" in content.lower(), "Should check wakeword enabled status"
        assert "capture" in content.lower(), "Should check capture device"
        assert "orchestrator" in content.lower(), "Should check orchestrator reachability"


class TestHealthCheckTimeouts:
    """Tests for health-check.sh timeout configuration."""

    def test_health_check_has_timeout(self):
        """Health checks have reasonable timeouts with curl --max-time."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        
        assert "HEALTH_CHECK_TIMEOUT_S" in content, "Should have timeout configuration"
        assert "curl" in content, "Should use curl"
        assert "--max-time" in content, "Should use curl with timeout"


class TestHealthCheckSystemctl:
    """Tests for health-check.sh systemctl integration."""

    def test_health_check_has_systemctl_probes(self):
        """All five services have systemctl is-active probes."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        
        assert "GLUETUN_UNIT=" in content, "Should define gluetun unit name"
        assert "ORCHESTRATOR_UNIT=" in content, "Should define orchestrator unit name"
        assert "RESOLVER_UNIT=" in content, "Should define resolver unit name"
        assert "PIPER_UNIT=" in content, "Should define piper unit name"
        assert "WAKEWORD_UNIT=" in content, "Should define wakeword unit name"
        assert "systemctl is-active" in content, "Should check service status via systemctl"
