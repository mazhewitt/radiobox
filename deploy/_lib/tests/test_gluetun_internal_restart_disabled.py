"""Run from repo root: python3 -m unittest deploy._lib.tests.test_gluetun_internal_restart_disabled

container-self-healing: gluetun does not enter its internal ~7s restart loop.
gluetun.env.j2 sets HEALTH_RESTART_VPN=off, so a failing internal healthcheck
no longer tears down and reconnects OpenVPN on gluetun's own cadence; gluetun
keeps reporting unhealthy on its control-server port (:9999), which the
Quadlet HealthCmd probes, and HealthOnFailure=kill hands recovery to the unit.

Dependency-free text assertions (the gate's bare python3 has no jinja2).
"""

from __future__ import annotations

import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
ENV_TEMPLATE = REPO_ROOT / "deploy/ansible/roles/env_rendering/templates/gluetun.env.j2"
QUADLET = REPO_ROOT / "deploy/ansible/roles/quadlet_install/templates/radiobox-gluetun.container.j2"


def _settings(text: str) -> list[str]:
    return [
        line.strip()
        for line in text.splitlines()
        if line.strip() and not line.strip().startswith("#")
    ]


class GluetunInternalRestartDisabledTests(unittest.TestCase):
    # spec: container-self-healing/gluetun-does-not-enter-its-internal-7s-restart-loop
    def test_internal_vpn_restart_off_and_unhealthy_reported_until_unit_recreate(self):
        settings = _settings(ENV_TEMPLATE.read_text())
        # THEN: gluetun's internal OpenVPN restart-on-unhealthy is disabled,
        # exactly once, with no conflicting value.
        restart = [s for s in settings if s.startswith("HEALTH_RESTART_VPN=")]
        self.assertEqual(restart, ["HEALTH_RESTART_VPN=off"])
        # AND: the health server is not moved off the control-server port.
        self.assertFalse(
            [s for s in settings if s.startswith("HEALTH_SERVER_ADDRESS=")]
        )

        quadlet = QUADLET.read_text()
        container = quadlet.split("\n[Container]\n", 1)[1].split("\n[Service]\n", 1)[0]
        # AND: the unit-level healthcheck reads gluetun's :9999 health and,
        # on failure, kills the container so the unit recreates it.
        health_cmd = [
            line for line in container.splitlines() if line.startswith("HealthCmd=")
        ]
        self.assertEqual(len(health_cmd), 1)
        self.assertIn("127.0.0.1:9999", health_cmd[0])
        self.assertIn("HealthOnFailure=kill\n", container)


if __name__ == "__main__":
    unittest.main()
