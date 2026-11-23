"""Whole-script runtime contract of deploy/satellite/health-check.sh.

The script is sourced with only the remote shell (run_remote_root) stubbed:
target resolution, the verify-manifest load and every check_* run for real.
The stub answers canned unit states and /health bodies and records every
command the script would have run on the target, so the tests can assert both
the result and exactly what was (and was not) executed there.
"""
import json
import os
import re
import subprocess
import tempfile
from pathlib import Path

import pytest

SCRIPT = Path(__file__).parent.parent / "health-check.sh"

MANIFEST = "\n".join([
    "VERIFY_UNITS=radiobox-gluetun radiobox-orchestrator radiobox-resolver radiobox-piper radiobox-wakeword",
    "GLUETUN_HEALTH_URL=http://127.0.0.1:9999/",
    "ORCHESTRATOR_HEALTH_URL=http://127.0.0.1:8080/health",
    "RESOLVER_HEALTH_URL=http://127.0.0.1:3000/health",
    "PIPER_HEALTH_URL=http://127.0.0.1:5000/health",
    "WAKEWORD_HEALTH_URL=http://127.0.0.1:8091/health",
    "AIRPLAY_STATUS_URL=http://127.0.0.1:8093/status",
    "RESOLVER_PORT=3000",
    "BBC_CDP_PORT=9222",
    "WAKEWORD_HEALTH_PORT=8091",
    "GLUETUN_HEALTH_PORT=9999",
    "XVF_USB_ID=20b1:4f00",
])

HEALTHY_BODIES = {
    "ORCH_BODY": '{"orchestrator":{"running":true},"resolver":{"reachable":true},'
                 '"ranker":{"status":"ok","last_probe_at":"2026-11-23T00:00:00Z"}}',
    "RESOLVER_BODY": '{"resolver":{"running":true},"vpn":{"connected":true},'
                     '"browser":{"running":true}}',
    "PIPER_BODY": '{"ready":true}',
    "WAKE_BODY": '{"running":true,"enabled":true,"input_mode":"alsa","capture_ms":4000,'
                 '"vad_tail_ms":300,"vad_no_speech_ms":500,"capture_device_visible":true,'
                 '"playback_device_visible":true,"orchestrator":{"reachable":true}}'
                 'HTTPSTATUS:200',
}

SERVICE_URLS = {
    "gluetun": "127.0.0.1:9999",
    "orchestrator": "127.0.0.1:8080",
    "resolver": "127.0.0.1:3000",
    "piper": "127.0.0.1:5000",
    "wakeword": "127.0.0.1:8091",
}


def run_health_check(*args: str, inactive: str = "", unknown: str = "",
                     target_env: dict | None = None,
                     **bodies: str) -> tuple[int, str, list[str]]:
    """Run health-check.sh main; returns (exit code, stdout, remote commands)."""
    harness = f'''
        source "{SCRIPT}" {" ".join(args)}
        set +e
        log() {{ echo "$*" >&2; }}
        run_remote_root() {{
            printf '%s\\t%s\\n' "$(remote_target)" "$1" >> "$REMOTE_LOG"
            case "$1" in
                *"systemctl is-active"*)
                    for u in $UNKNOWN; do
                        if [[ "$1" == *"$u"* ]]; then return 255; fi
                    done
                    for u in $INACTIVE; do
                        if [[ "$1" == *"$u"* ]]; then echo inactive; return; fi
                    done
                    echo active ;;
                *verify-manifest.env*) printf '%s\\n' "$MANIFEST" ;;
                *9999*|*GLUETUN_FIREWALL*) echo true ;;
                *8080/health*) printf '%s' "$ORCH_BODY" ;;
                *3000/health*) printf '%s' "$RESOLVER_BODY" ;;
                *5000/health*) printf '%s' "$PIPER_BODY" ;;
                *8091/health*) printf '%s' "$WAKE_BODY" ;;
            esac
        }}
        main
    '''
    fd, name = tempfile.mkstemp(prefix="hc-remote-", suffix=".log")
    os.close(fd)
    log_path = Path(name)
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(("VM_", "RADIOBOX_TARGET_"))}
    env.update(target_env if target_env is not None
               else {"VM_PROVIDER": "ssh", "VM_HOST": "vm.test", "VM_USER": "radiobox"})
    env.update({"INACTIVE": inactive, "UNKNOWN": unknown, "MANIFEST": MANIFEST, "REMOTE_LOG": str(log_path),
                **HEALTHY_BODIES, **bodies})
    proc = subprocess.run(["bash", "-c", harness], capture_output=True, text=True, env=env)
    commands = log_path.read_text().splitlines()
    log_path.unlink()
    return proc.returncode, proc.stdout, commands


def check(payload: dict, service: str) -> dict:
    return next(c for c in payload["checks"] if c["service"] == service)


# spec: device-health/healthy-vm-target-passes-the-runtime-check
def test_healthy_vm_target_reports_healthy_and_exits_zero():
    code, out, _ = run_health_check("--json")
    payload = json.loads(out)
    for service in ("gluetun", "orchestrator", "resolver", "piper", "wakeword"):
        assert check(payload, service)["status"] == "healthy", check(payload, service)
    assert payload["overall"] == "healthy"
    assert code == 0

    human_code, human, _ = run_health_check()
    assert "Overall Status: HEALTHY" in human
    assert human_code == 0


# spec: device-health/default-output-is-a-terse-human-summary
def test_default_output_is_terse_human_summary_naming_failing_and_degraded_checks():
    code, out, _ = run_health_check(
        inactive="radiobox-piper.service",
        RESOLVER_BODY='{"resolver":{"running":true},"vpn":{"connected":false},"browser":{"running":true}}')
    # Not JSON: an operator reads it directly.
    with pytest.raises(json.JSONDecodeError):
        json.loads(out)
    assert not out.lstrip().startswith("{")
    assert len(out.splitlines()) <= 25
    assert "Overall Status: FAILED" in out
    assert re.search(r"Piper:\s+failed \(piper service unit is not active", out), out
    assert re.search(r"Resolver:\s+degraded \(resolver is running but VPN is not connected\)", out), out
    assert "Failed:   1 services" in out
    assert "Degraded: 1 services" in out
    assert code == 2


# spec: device-health/health-check-remains-side-effect-free
def test_health_check_runs_only_loopback_probes_and_state_inspection():
    code, _, commands = run_health_check("--json")
    assert code == 0
    assert commands
    allowed = [
        r"cat '/etc/radiobox/verify-manifest\.env'",
        r"systemctl is-active --quiet 'radiobox-[a-z]+\.service' 2>/dev/null && echo active \|\| echo inactive",
        r"curl -f?sSL --max-time \d+ (-w 'HTTPSTATUS:%\{http_code\}' )?http://127\.0\.0\.1:\d+/health",
        r"podman exec radiobox-gluetun wget -qO- --timeout=\d+ http://127\.0\.0\.1:\d+/ >/dev/null && echo true \|\| echo false",
        r"grep -q '\^GLUETUN_FIREWALL=on\$' /etc/radiobox/gluetun\.env .*",
    ]
    for line in commands:
        _, _, cmd = line.partition("\t")
        assert any(re.fullmatch(p, cmd) for p in allowed), f"unexpected remote command: {cmd}"
        assert not re.search(r"\b(restart|start|stop|reload|kill)\b", cmd.replace("is-active", "")), cmd
        assert not re.search(r"/(play|resolve|speak|fixture|listen|vpn)\b|-X\s*POST|--data|-d ", cmd), cmd


# spec: device-health/inactive-unit-reports-failed
@pytest.mark.parametrize("state", ["inactive", "unknown"])
@pytest.mark.parametrize("service", list(SERVICE_URLS))
def test_inactive_unit_reports_failed_without_http_probe(service, state):
    unit = f"radiobox-{service}.service"
    # "unknown" = the systemctl probe itself errors on the target.
    code, out, commands = run_health_check("--json", **{state: unit})
    payload = json.loads(out)
    result = check(payload, service)
    assert result["status"] == "failed", result
    assert f"state={state}" in result["message"], result
    assert any("systemctl is-active" in c and unit in c for c in commands)
    probed = [c for c in commands if SERVICE_URLS[service] in c]
    assert probed == [], probed
    assert code == 2


# spec: device-health/laptop-driven-vm-check-uses-the-configured-target-abstraction
def test_target_resolved_from_existing_deploy_configuration_variables():
    code, out, commands = run_health_check(
        "--json",
        target_env={"RADIOBOX_TARGET_HOST": "radiobox-vm.local",
                    "RADIOBOX_TARGET_USER": "operator",
                    "RADIOBOX_TARGET_PORT": "2222"})
    payload = json.loads(out)
    assert payload["target"] == {"provider": "ssh", "host": "radiobox-vm.local"}
    assert commands
    assert all(c.startswith("operator@radiobox-vm.local\t") for c in commands), commands
    assert payload["overall"] == "healthy"
    assert code == 0


# spec: device-health/optional-service-is-intentionally-not-required
def test_optional_service_not_deployed_is_skipped_not_required_and_overall_healthy():
    code, out, _ = run_health_check("--json")
    payload = json.loads(out)
    for service in ("pipewire", "airplay"):
        result = check(payload, service)
        assert result["required"] is False, result
        assert result["status"] == "skipped", result
    assert payload["summary"]["skipped"] == 2
    assert payload["overall"] == "healthy"
    assert code == 0
