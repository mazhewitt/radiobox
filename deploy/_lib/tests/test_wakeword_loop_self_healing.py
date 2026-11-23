"""Run from repo root: python3 -m unittest deploy._lib.tests.test_wakeword_loop_self_healing

wake-word-loop: the wakeword Quadlet's healthcheck leaves a healthy
container alone, and the wake-stop fixture e2e script skips explicitly.

The Quadlet checks are textual (the shared template is the single source of
truth on both the Pi and the Fusion VM); the skip check runs the real script
with `ssh` replaced by an exported bash function, so nothing leaves the host.

Dependency-free to match the other deploy tests run via
`python3 -m unittest discover`.
"""

from __future__ import annotations

import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

from deploy._lib.tests.test_gluetun_restart_backoff import directive, parse_sections


REPO_ROOT = Path(__file__).resolve().parents[3]

WAKEWORD_UNIT = (
    REPO_ROOT
    / "deploy/ansible/roles/quadlet_install/templates/radiobox-wakeword.container.j2"
)
STOP_FIXTURE_E2E = REPO_ROOT / "deploy/satellite/tests/wakeword-stop-fixture-e2e.sh"


def _satellite_health_port() -> int:
    # The port the wakeword's loopback health server actually binds: the
    # default of run_health_server, which wakeword.py starts with no port.
    source = (REPO_ROOT / "satellite/src/http_server.py").read_text()
    match = re.search(r"def run_health_server\([^)]*port: int = (\d+)\)", source)
    assert match, "run_health_server default port not found"
    return int(match.group(1))


SATELLITE_HEALTH_PORT = _satellite_health_port()


class WakewordQuadletSelfHealingTests(unittest.TestCase):
    def setUp(self) -> None:
        self.sections = parse_sections(WAKEWORD_UNIT.read_text())
        self.container = self.sections.get("Container", [])
        self.service = self.sections.get("Service", [])

    # spec: wake-word-loop/healthy-service-is-not-restarted
    def test_healthy_service_is_not_restarted(self):
        # The probe must hit the wakeword's own loopback /health endpoint: a
        # wrong port or path would fail on every probe of a healthy service
        # and get it killed every ~30 s.
        health_cmd = directive(self.container, "HealthCmd").split()
        self.assertEqual(health_cmd[-1], f"http://127.0.0.1:{SATELLITE_HEALTH_PORT}/health")
        # curl -f: a non-2xx /health is the only failing probe.
        self.assertEqual(health_cmd[0], "curl")
        self.assertTrue(
            any(arg.startswith("-") and not arg.startswith("--") and "f" in arg for arg in health_cmd)
        )
        # Kill is tied to a FAILING probe only, and the restart policy is
        # on-failure (not always), so a container whose /health answers 200
        # on every probe is never killed nor restarted by the healthcheck.
        self.assertEqual(directive(self.container, "HealthOnFailure"), "kill")
        self.assertEqual(directive(self.service, "Restart"), "on-failure")
        # No timer-driven restart source that would recycle a healthy unit.
        for key in ("WatchdogSec", "RuntimeMaxSec"):
            self.assertIsNone(directive(self.service, key), key)


class MissingWakeStopFixtureSkipTests(unittest.TestCase):
    # spec: wake-word-loop/missing-wake-stop-fixture-is-an-explicit-skip
    def test_missing_wake_stop_fixture_is_an_explicit_skip(self):
        fixture = "/opt/radiobox/fixtures/absent-wake-stop.wav"
        with tempfile.TemporaryDirectory() as tmp:
            calls = Path(tmp) / "ssh-calls.log"
            # Fake ssh/scp: the guest has no fixture (the probe naming it
            # fails), ASR reads and answers, everything else succeeds. The
            # remote script arrives %q-quoted, so match on the path alone.
            stub = (
                'ssh() { printf "%s\\n---\\n" "$*" >> "$SSH_CALLS"; '
                'case "$*" in '
                '*absent-wake-stop*) return 1 ;; '
                "*RADIOBOX_ASR_URL*) echo http://asr.invalid:8646 ;; "
                "esac; return 0; }; export -f ssh; "
                'scp() { printf "scp %s\\n---\\n" "$*" >> "$SSH_CALLS"; }; '
                "export -f scp; "
            )
            env = dict(os.environ)
            env.update(
                VM_HOST="guest.invalid",
                VM_USER="tester",
                VM_PORT="22",
                SSH_CALLS=str(calls),
                RADIOBOX_WAKE_STOP_FIXTURE_PATH=fixture,
            )
            result = subprocess.run(
                ["bash", "-c", stub + f'bash "{STOP_FIXTURE_E2E}"'],
                capture_output=True,
                text=True,
                env=env,
                timeout=60,
            )
            logged = calls.read_text() if calls.exists() else ""

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(
            f"skip: wake-stop fixture missing on guest at {fixture}", result.stderr
        )
        self.assertIn("test", logged)
        self.assertIn(fixture, logged)
        # Skipped explicitly before any play command reaches /listen.
        self.assertNotIn("/listen", logged)


if __name__ == "__main__":
    unittest.main()
