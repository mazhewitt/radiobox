"""Tests for the health-check.sh script aggregation and classification logic."""
import json
import os
import re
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
        """health-check.sh checks gluetun, orchestrator, resolver, piper, wakeword,
        plus the conditional pipewire + airplay audio-engine services."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()

        assert "gluetun" in content.lower(), "Should check gluetun"
        assert "orchestrator" in content.lower(), "Should check orchestrator"
        assert "resolver" in content.lower(), "Should check resolver"
        assert "piper" in content.lower(), "Should check piper"
        assert "wakeword" in content.lower(), "Should check wakeword"
        assert "check_pipewire" in content, "Should check pipewire (pipewire-airplay-zones)"
        assert "check_airplay" in content, "Should check airplay sidecar (pipewire-airplay-zones)"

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
        # The URL itself comes from the target's verify-manifest.env (11-B).
        remote_sh = Path(__file__).parents[2] / "lib" / "remote.sh"
        assert "GLUETUN_HEALTH_URL" in remote_sh.read_text(), "Manifest loader should provide it"
        assert "load_verify_manifest" in content, "Should load the verify manifest"
        assert "[ip getter] Public IP address is" not in content, "Should not scrape Gluetun logs"

    def test_wakeword_degradation_detection(self):
        """Script detects wakeword degradation (disabled, no device, orchestrator)."""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()

        assert "enabled" in content.lower(), "Should check wakeword enabled status"
        assert "capture" in content.lower(), "Should check capture device"
        assert "orchestrator" in content.lower(), "Should check orchestrator reachability"

    def test_wakeword_503_stall_classified_failed(self):
        """A wakeword /health 503 (stalled audio loop) is classified failed, not a
        parse error: the probe captures the HTTP status code (not curl -f, which
        would discard the 503 body) and the 503 branch sets a failed status with
        a stall-specific message. (self-healing-unattended-operation)"""
        script_path = Path(__file__).parent.parent / "health-check.sh"
        content = script_path.read_text()

        # The wakeword probe must capture the HTTP status code rather than -f.
        assert "HTTPSTATUS:%{http_code}" in content, (
            "wakeword probe should capture the HTTP status code so a 503 stall "
            "is distinguishable from an unreachable endpoint"
        )
        assert 'curl -fsSL --max-time ${HEALTH_CHECK_TIMEOUT_S} ${WAKEWORD_HEALTH_URL}' not in content, (
            "wakeword probe must not use curl -f, which discards the 503 body"
        )
        # There must be an explicit 503 branch classifying the stall as failed.
        assert '"503"' in content, "Should branch on HTTP 503 for the wakeword stall"
        assert "audio capture loop stalled" in content, (
            "503 branch should emit a stall-specific message"
        )
        assert "audio_loop_last_tick_ms_ago" in content, (
            "503 detail should surface the stall age"
        )


class TestCheckWakewordFunctional:
    """Functionally exercise check_wakeword() by sourcing the script and stubbing
    the remote. Covers the HTTPSTATUS split + 503 classification + the
    marker-less partial-response guard (which static text checks would miss)."""

    @staticmethod
    def _run_check_wakeword(canned: str) -> dict:
        script = Path(__file__).parent.parent / "health-check.sh"
        # Source the (source-guarded) script, override the remote so no SSH/curl
        # happens, feed a canned `curl -w HTTPSTATUS:%{http_code}` response, run
        # check_wakeword, and print the resulting classification.
        harness = f'''
            set +e
            source "{script}"
            run_remote_root() {{ printf '%s' "$CANNED"; }}
            systemctl_is_active() {{ echo active; }}
            check_wakeword
            printf 'STATUS=%s\\n' "$WAKEWORD_STATUS"
            printf 'MSG=%s\\n' "$WAKEWORD_MESSAGE"
            printf 'DETAIL=%s\\n' "$WAKEWORD_DETAIL"
        '''
        out = subprocess.run(
            ["bash", "-c", harness],
            capture_output=True, text=True, env={**os.environ, "CANNED": canned},
        ).stdout
        result = {}
        for line in out.splitlines():
            if "=" in line:
                k, _, v = line.partition("=")
                result[k] = v
        return result

    _HEALTHY_FIELDS = (
        '"running":true,"enabled":true,"input_mode":"alsa","capture_ms":4000,'
        '"vad_tail_ms":300,"vad_no_speech_ms":500,"capture_device_visible":true,'
        '"playback_device_visible":true,"orchestrator":{"reachable":true}'
    )

    def test_503_stall_classified_failed(self):
        body = "{" + self._HEALTHY_FIELDS + ',"audio_loop_alive":false,"audio_loop_last_tick_ms_ago":41234}'
        res = self._run_check_wakeword(body + "HTTPSTATUS:503")
        assert res["STATUS"] == "failed"
        assert "audio capture loop stalled" in res["MSG"]
        assert "41234" in res["DETAIL"]

    def test_200_healthy(self):
        body = "{" + self._HEALTHY_FIELDS + ',"audio_loop_alive":true,"audio_loop_last_tick_ms_ago":12}'
        res = self._run_check_wakeword(body + "HTTPSTATUS:200")
        assert res["STATUS"] == "healthy", res

    def test_markerless_partial_response_is_unreachable_not_healthy(self):
        # curl died mid-response: a valid JSON fragment with no HTTPSTATUS marker
        # must NOT be mis-read as healthy.
        res = self._run_check_wakeword("{" + self._HEALTHY_FIELDS + ',"audio_loop_alive":true}')
        assert res["STATUS"] == "failed"
        assert "unreachable" in res["MSG"]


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
        assert "PIPEWIRE_UNIT=" in content, "Should define pipewire unit name"
        assert "AIRPLAY_UNIT=" in content, "Should define airplay unit name"
        assert "systemctl is-active" in content, "Should check service status via systemctl"


class TestCheckConditionalAudioServices:
    """Functionally exercise check_pipewire()/check_airplay() — the conditional
    pipewire-airplay-zones units. Verifies skipped-when-not-in-manifest and the
    deployed-but-down/healthy paths by sourcing the script and stubbing the
    verify-manifest unit list + remote probes."""

    @staticmethod
    def _run(func: str, *, installed: bool, active: bool = True, probe: str = "") -> dict:
        script = Path(__file__).parent.parent / "health-check.sh"
        units_sh = "radiobox-pipewire radiobox-airplay" if installed else "radiobox-gluetun"
        active_sh = "active" if active else "inactive"
        var = func.split("_", 1)[1].upper()  # check_pipewire -> PIPEWIRE
        harness = f'''
            set +e
            source "{script}"
            VERIFY_UNITS="{units_sh}"
            systemctl_is_active() {{ echo "{active_sh}"; }}
            run_remote_root() {{ printf '%s' "$PROBE"; }}
            {func}
            printf 'STATUS=%s\\n' "${{{var}_STATUS}}"
            printf 'MSG=%s\\n' "${{{var}_MESSAGE}}"
            printf 'DETAIL=%s\\n' "${{{var}_DETAIL}}"
        '''
        out = subprocess.run(
            ["bash", "-c", harness],
            capture_output=True, text=True, env={**os.environ, "PROBE": probe},
        ).stdout
        result = {}
        for line in out.splitlines():
            if "=" in line:
                k, _, v = line.partition("=")
                result[k] = v
        return result

    def test_pipewire_skipped_when_not_installed(self):
        res = self._run("check_pipewire", installed=False)
        assert res["STATUS"] == "skipped", res
        assert "not deployed" in res["MSG"]

    def test_pipewire_failed_when_installed_but_inactive(self):
        res = self._run("check_pipewire", installed=True, active=False)
        assert res["STATUS"] == "failed", res

    def test_pipewire_healthy_when_graph_answers(self):
        res = self._run("check_pipewire", installed=True, active=True, probe="true")
        assert res["STATUS"] == "healthy", res

    def test_pipewire_degraded_when_graph_silent(self):
        res = self._run("check_pipewire", installed=True, active=True, probe="false")
        assert res["STATUS"] == "degraded", res

    def test_airplay_skipped_when_not_installed(self):
        res = self._run("check_airplay", installed=False)
        assert res["STATUS"] == "skipped", res
        assert "not deployed" in res["MSG"]

    def test_airplay_healthy_with_unreachable_onkyo(self):
        # /status answering with reachable=false is HEALTHY (idle Onkyo is normal).
        res = self._run("check_airplay", installed=True, active=True, probe='{"reachable": false}')
        assert res["STATUS"] == "healthy", res
        assert "onkyo_reachable" in res["DETAIL"]
        assert "false" in res["DETAIL"]

    def test_airplay_healthy_with_reachable_onkyo(self):
        res = self._run("check_airplay", installed=True, active=True, probe='{"reachable": true}')
        assert res["STATUS"] == "healthy", res
        assert "true" in res["DETAIL"]

    def test_airplay_failed_when_status_unreachable(self):
        res = self._run("check_airplay", installed=True, active=True, probe="")
        assert res["STATUS"] == "failed", res
        assert "unreachable" in res["MSG"]


class TestHealthCheckMainEndToEnd:
    """Run the whole health check (main) with every remote probe stubbed:
    each check_* runs against canned unit states and /health bodies, then the
    overall result, the --json payload and the exit status are asserted."""

    _HEALTHY_BODIES = {
        "ORCH_BODY": '{"orchestrator":{"running":true},"resolver":{"reachable":true},'
                     '"ranker":{"status":"ok","last_probe_at":"2026-11-23T00:00:00Z"}}',
        "RESOLVER_BODY": '{"resolver":{"running":true},"vpn":{"connected":true},'
                         '"browser":{"running":true}}',
        "PIPER_BODY": '{"ready":true}',
        "WAKE_BODY": "{" + TestCheckWakewordFunctional._HEALTHY_FIELDS
                     + ',"audio_loop_alive":true,"audio_loop_last_tick_ms_ago":12}HTTPSTATUS:200',
    }

    @staticmethod
    def _run_main(*args: str, inactive: str = "", **bodies: str) -> tuple[int, str]:
        script = Path(__file__).parent.parent / "health-check.sh"
        script_args = " ".join(args)
        harness = f'''
            source "{script}" {script_args}
            set +e
            log() {{ echo "$*" >&2; }}
            load_vm_target() {{ VM_PROVIDER=fusion; VM_HOST=test-host; }}
            load_verify_manifest() {{
                GLUETUN_HEALTH_URL=http://gluetun.test
                ORCHESTRATOR_HEALTH_URL=http://orchestrator.test
                RESOLVER_HEALTH_URL=http://resolver.test
                PIPER_HEALTH_URL=http://piper.test
                WAKEWORD_HEALTH_URL=http://wakeword.test
                VERIFY_UNITS="radiobox-gluetun radiobox-orchestrator radiobox-resolver radiobox-piper radiobox-wakeword"
            }}
            run_remote_root() {{
                case "$1" in
                    *"systemctl is-active"*)
                        for u in $INACTIVE; do
                            if [[ "$1" == *"$u"* ]]; then echo inactive; return; fi
                        done
                        echo active ;;
                    *gluetun.test*|*GLUETUN_FIREWALL*) echo true ;;
                    *orchestrator.test*) printf '%s' "$ORCH_BODY" ;;
                    *resolver.test*) printf '%s' "$RESOLVER_BODY" ;;
                    *piper.test*) printf '%s' "$PIPER_BODY" ;;
                    *wakeword.test*) printf '%s' "$WAKE_BODY" ;;
                esac
            }}
            main
        '''
        env = {**os.environ, "INACTIVE": inactive,
               **TestHealthCheckMainEndToEnd._HEALTHY_BODIES, **bodies}
        proc = subprocess.run(["bash", "-c", harness], capture_output=True, text=True, env=env)
        return proc.returncode, proc.stdout

    @classmethod
    def _run_json(cls, **kwargs) -> tuple[int, dict]:
        code, out = cls._run_main("--json", **kwargs)
        return code, json.loads(out)

    @staticmethod
    def _check(payload: dict, service: str) -> dict:
        return next(c for c in payload["checks"] if c["service"] == service)

    def test_all_healthy_baseline_exits_zero(self):
        code, payload = self._run_json()
        assert payload["overall"] == "healthy", payload
        assert code == 0

    # spec: device-health/json-output-is-available-explicitly
    def test_json_output_carries_overall_checked_at_target_and_checks(self):
        code, payload = self._run_json()
        assert set(payload) >= {"overall", "checked_at", "target", "checks"}
        assert payload["target"] == {"provider": "fusion", "host": "test-host"}
        assert re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", payload["checked_at"])
        services = [c["service"] for c in payload["checks"]]
        assert services == ["gluetun", "orchestrator", "resolver", "piper",
                            "wakeword", "pipewire", "airplay"]
        # The JSON is the same evaluation the human summary reports.
        human_code, human = self._run_main()
        assert "Overall Status: HEALTHY" in human
        assert human_code == code == 0
        degraded_code, degraded = self._run_json(
            RESOLVER_BODY='{"resolver":{"running":true},"vpn":{"connected":false},"browser":{"running":true}}')
        assert degraded["overall"] == "degraded"
        human_code, human = self._run_main(
            RESOLVER_BODY='{"resolver":{"running":true},"vpn":{"connected":false},"browser":{"running":true}}')
        assert "Overall Status: DEGRADED" in human
        assert human_code == degraded_code == 1

    @pytest.mark.parametrize("unavailable", [
        {"inactive": "radiobox-resolver.service", "reason": "not active"},
        {"RESOLVER_BODY": "", "reason": "unreachable"},
        {"RESOLVER_BODY": '{"resolver":{"running":"yes"}}', "reason": "malformed"},
        {"inactive": "radiobox-piper.service", "service": "piper", "reason": "not active"},
        {"PIPER_BODY": '{"ready":false}', "service": "piper", "reason": "malformed"},
    ], ids=["unit-inactive", "endpoint-unreachable", "endpoint-malformed",
            "piper-unit-inactive", "piper-endpoint-not-ready"])
    # spec: device-health/required-service-is-unavailable
    def test_required_service_unavailable_fails_with_exit_two(self, unavailable):
        unavailable = dict(unavailable)
        service = unavailable.pop("service", "resolver")
        reason = unavailable.pop("reason")
        code, payload = self._run_json(**unavailable)
        check = self._check(payload, service)
        assert check["status"] == "failed", check
        assert reason in check["message"], check
        assert check["required"] is True
        assert payload["overall"] == "failed"
        assert code == 2

    @pytest.mark.parametrize("body", [
        '{"resolver":{"running":true},"vpn":{"connected":false},"browser":{"running":true}}',
        '{"resolver":{"running":true},"vpn":{"connected":true},"browser":{"running":false}}',
    ], ids=["vpn-disconnected", "browser-not-running"])
    # spec: device-health/resolver-tier-2-and-tier-3-readiness-is-degraded
    def test_resolver_tier2_tier3_readiness_degraded_exits_one(self, body):
        code, payload = self._run_json(RESOLVER_BODY=body)
        check = self._check(payload, "resolver")
        assert check["status"] == "degraded", check
        assert payload["overall"] == "degraded"
        assert code == 1

    # spec: device-health/wakeword-orchestrator-reachability-is-checked
    def test_wakeword_orchestrator_reachability_drives_degradation_and_detail(self):
        fields = TestCheckWakewordFunctional._HEALTHY_FIELDS.replace(
            '"orchestrator":{"reachable":true}', '"orchestrator":{"reachable":false}')
        unreachable = "{" + fields + ',"audio_loop_alive":true}HTTPSTATUS:200'
        _, payload = self._run_json(WAKE_BODY=unreachable)
        check = self._check(payload, "wakeword")
        assert check["status"] == "degraded", check
        assert check["detail"]["orchestrator_reachable"] is False
        assert payload["overall"] == "degraded"

        _, payload = self._run_json()
        check = self._check(payload, "wakeword")
        assert check["status"] == "healthy", check
        assert check["detail"]["orchestrator_reachable"] is True
