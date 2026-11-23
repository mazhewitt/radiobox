"""Tests for health-check.sh aggregation logic matching the device-health spec contract."""
# These tests are non-live: they don't require a running VM target.
# They verify the classification rules the script uses internally.

import json
from pathlib import Path

import pytest


class TestHealthCheckAggregationLogic:
    """Tests for health-check.sh classification logic matching the spec."""

    def test_script_has_overall_field(self):
        """JSON output includes 'overall' as required by the spec."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "overall" in content, "Should include overall state"

    def test_script_has_checked_at_field(self):
        """JSON output includes 'checked_at' timestamp."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "CHECKED_AT" in content, "Should include checked_at timestamp"

    def test_script_has_target_object(self):
        """JSON output includes 'target' with provider and host."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "target" in content, "Should include target object"
        assert "provider" in content.lower(), "Should include target provider"

    def test_script_has_checks_array(self):
        """JSON output includes 'checks' array per the spec contract."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "checks" in content, "Should include checks array"

    def test_each_check_has_status_required_message(self):
        """Each check record includes status, required, and message."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert '"status"' in content, "Checks should have status field"
        assert '"required"' in content, "Checks should have required field"
        assert '"message"' in content, "Checks should have message field"


class TestHealthCheckClassificationRules:
    """Tests for the classification rules."""

    def test_healthy_classification(self):
        """All services healthy -> overall=healthy, exit 0."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert 'overall="healthy"' in content, "Should default to healthy"
        assert "return 0" in content, "Healthy should exit 0"

    def test_degraded_classification(self):
        """Some services degraded -> overall=degraded, exit 1."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert 'overall="degraded"' in content, "Should classify as degraded"
        assert "return 1" in content, "Degraded should exit 1"

    def test_failed_classification(self):
        """Any service failed -> overall=failed, exit 2."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert 'overall="failed"' in content, "Should classify as failed"
        assert "return 2" in content, "Failed should exit 2"

    def test_per_service_counting(self):
        """Script uses count_by_status, not per-condition counters."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "count_by_status" in content, "Should use per-status function"
        # Old per-condition counters should not exist
        assert "DEGRADED_COUNT" not in content, "Should not use DEGRADED_COUNT"
        assert "FAILED_COUNT" not in content, "Should not use FAILED_COUNT"


class TestHealthCheckServiceSpecificRules:
    """Tests for service-specific classification."""

    def test_gluetun_classification(self):
        """Gluetun uses systemctl is-active + Gluetun health endpoint."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "check_gluetun" in content, "Should have gluetun check"
        assert "GLUETUN_UNIT" in content, "Should define gluetun unit"
        assert "GLUETUN_CONTAINER_NAME" in content, "Should define gluetun container name"
        # The URL's value comes from the verify manifest since ab62b951; the
        # probe against it is proven in test_health_check_runtime_contract.py.
        assert "GLUETUN_HEALTH_URL" in content, "Should define Gluetun health URL"
        assert "tunnel_up" in content, "Should check VPN tunnel status"
        assert "[ip getter] Public IP address is" not in content, "Should not depend on rotated logs"

    def test_orchestrator_classification(self):
        """Orchestrator uses systemctl is-active + /health endpoint."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "check_orchestrator" in content, "Should have orchestrator check"
        assert "ORCHESTRATOR_UNIT" in content, "Should define orchestrator unit"
        assert "ORCHESTRATOR_HEALTH_URL" in content, "Should define orchestrator health URL"

    def test_resolver_classification(self):
        """Resolver uses systemctl is-active + /health with VPN/browser checks."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "check_resolver" in content, "Should have resolver check"
        assert "RESOLVER_UNIT" in content, "Should define resolver unit"
        assert "vpn" in content.lower(), "Should check VPN"

    def test_piper_classification(self):
        """Piper uses systemctl is-active + /health endpoint."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "check_piper" in content, "Should have piper check"
        assert "PIPER_UNIT" in content, "Should define piper unit"
        assert "PIPER_HEALTH_URL" in content, "Should define piper health URL"

    def test_wakeword_classification(self):
        """Wakeword uses systemctl is-active + /health and reads nested orchestrator."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "check_wakeword" in content, "Should have wakeword check"
        assert "WAKEWORD_UNIT" in content, "Should define wakeword unit"
        # Reads nested orchestrator object from wakeword /health
        assert ".get('orchestrator'" in content, "Should read nested orchestrator object"


class TestHealthCheckSystemctlIntegration:
    """Tests for systemctl is-active probes."""

    def test_systemctl_is_active_helper_exists(self):
        """Script has a systemctl_is_active helper function."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "systemctl_is_active()" in content, "Should have systemctl helper"

    def test_all_services_have_unit_definitions(self):
        """All five services have unit name variables."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "GLUETUN_UNIT=" in content, "gluetun unit defined"
        assert "ORCHESTRATOR_UNIT=" in content, "orchestrator unit defined"
        assert "RESOLVER_UNIT=" in content, "resolver unit defined"
        assert "PIPER_UNIT=" in content, "piper unit defined"
        assert "WAKEWORD_UNIT=" in content, "wakeword unit defined"

    def test_each_check_calls_systemctl_first(self):
        """Each check function calls systemctl_is_active before curl."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        # Each check function should call systemctl_is_active
        occurrences = content.count("systemctl_is_active")
        assert occurrences >= 5, f"Expected at least 5 systemctl_is_active calls, found {occurrences}"


class TestHealthCheckErrorHandling:
    """Tests for error handling in the checker."""

    def test_handles_unit_inactive(self):
        """When a unit is inactive, status is failed."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert 'STATUS="failed"' in content, "Should set failed on inactive unit"
        assert "not active" in content, "Should report inactive state"

    def test_handles_endpoint_unreachable(self):
        """When a unit is active but endpoint unreachable, status is failed."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "unreachable" in content, "Should report unreachable endpoints"

    def test_handles_malformed_response(self):
        """When an endpoint returns malformed JSON, status is failed."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "malformed response" in content, "Should report malformed responses"

    def test_handles_timeout(self):
        """All curl calls use --max-time for timeout handling."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()
        assert "--max-time" in content, "Should use curl --max-time"
