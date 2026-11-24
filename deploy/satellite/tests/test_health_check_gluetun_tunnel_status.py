"""Gluetun check of deploy/satellite/health-check.sh: tunnel status and kill-switch detail.

The script is sourced and main runs for real; only the remote shell
(run_remote_root) is stubbed. The stub answers the Gluetun health-endpoint
probe (podman exec ... wget) as told, and runs the kill-switch grep for real
against a temporary gluetun.env, so the AND of both firewall lines is the
script's own logic.
"""
import json
import os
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

HARNESS = f'''
    source "{SCRIPT}" --json
    set +e
    log() {{ echo "$*" >&2; }}
    run_remote_root() {{
        printf '%s\\n' "$1" >> "$REMOTE_LOG"
        case "$1" in
            *"systemctl is-active"*) echo active ;;
            *verify-manifest.env*) printf '%s\\n' "$MANIFEST" ;;
            *"podman exec radiobox-gluetun wget"*"http://127.0.0.1:9999/"*)
                if [[ "$GLUETUN_ANSWERS" == yes ]]; then echo true; else echo false; fi ;;
            *GLUETUN_FIREWALL*) bash -c "${{1//\\/etc\\/radiobox\\/gluetun.env/$GLUETUN_ENV}}" ;;
        esac
    }}
    main
'''


def run_gluetun_check(health_answers: bool, gluetun_env: str) -> tuple[dict, list[str]]:
    with tempfile.TemporaryDirectory(prefix="hc-gluetun-") as tmp:
        env_file = Path(tmp) / "gluetun.env"
        env_file.write_text(gluetun_env)
        log_path = Path(tmp) / "remote.log"
        log_path.touch()
        env = {k: v for k, v in os.environ.items()
               if not k.startswith(("VM_", "RADIOBOX_TARGET_"))}
        env.update({"VM_PROVIDER": "ssh", "VM_HOST": "vm.test", "VM_USER": "radiobox",
                    "MANIFEST": MANIFEST, "REMOTE_LOG": str(log_path),
                    "GLUETUN_ENV": str(env_file),
                    "GLUETUN_ANSWERS": "yes" if health_answers else "no"})
        proc = subprocess.run(["bash", "-c", HARNESS], capture_output=True, text=True, env=env)
        commands = log_path.read_text().splitlines()
    payload = json.loads(proc.stdout)
    gluetun = next(c for c in payload["checks"] if c["service"] == "gluetun")
    return gluetun, commands


def assert_unit_active_and_endpoint_probed(commands: list[str]) -> None:
    assert any("systemctl is-active" in c and "radiobox-gluetun.service" in c for c in commands), commands
    assert any(c.startswith("podman exec radiobox-gluetun wget")
               and "http://127.0.0.1:9999/" in c for c in commands), commands


@pytest.mark.parametrize("gluetun_env, killswitch_on", [
    ("GLUETUN_FIREWALL=on\nFIREWALL=on\n", True),
    ("GLUETUN_FIREWALL=on\nFIREWALL=off\n", False),
    ("GLUETUN_FIREWALL=off\nFIREWALL=on\n", False),
    ("", False),
])
# spec: device-health/gluetun-is-healthy-with-tunnel-established
def test_gluetun_healthy_with_tunnel_established_reports_tunnel_up_and_killswitch(gluetun_env, killswitch_on):
    gluetun, commands = run_gluetun_check(health_answers=True, gluetun_env=gluetun_env)
    assert_unit_active_and_endpoint_probed(commands)
    # Kill-switch state is informational: status is healthy either way.
    assert gluetun["status"] == "healthy", gluetun
    assert gluetun["detail"] == {"tunnel_up": True, "killswitch_on": killswitch_on}, gluetun


# spec: device-health/gluetun-is-active-but-tunnel-not-confirmed
def test_gluetun_active_but_tunnel_not_confirmed_reports_degraded_tunnel_down():
    gluetun, commands = run_gluetun_check(health_answers=False,
                                          gluetun_env="GLUETUN_FIREWALL=on\nFIREWALL=on\n")
    assert_unit_active_and_endpoint_probed(commands)
    assert gluetun["status"] == "degraded", gluetun
    assert gluetun["detail"]["tunnel_up"] is False, gluetun
