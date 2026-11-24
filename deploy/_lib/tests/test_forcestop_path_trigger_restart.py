"""Run from repo root: python3 -m unittest deploy._lib.tests.test_forcestop_path_trigger_restart

Behavioural proof for spotify-degraded-stop: the host .path unit watching the
orchestrator's force-stop sentinel fires the oneshot, and the oneshot restarts
radiobox-librespot and then consumes the sentinel. The unit files are parsed
(systemd itself is not run); the real script is run with its /var/lib/radiobox
paths rewritten into a temp dir (a copy) and systemctl replaced by an exported
bash function that records each call.
"""

from __future__ import annotations

import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
SCRIPT = (
    REPO_ROOT / "deploy/ansible/roles/env_rendering/files/radiobox-librespot-forcestop.sh"
)
TEMPLATES = REPO_ROOT / "deploy/ansible/roles/quadlet_install/templates"
PATH_UNIT = TEMPLATES / "radiobox-librespot-forcestop.path.j2"
SERVICE_UNIT = TEMPLATES / "radiobox-librespot-forcestop.service.j2"
# The sentinel the orchestrator writes by default (forcestop.rs / config.rs).
ORCHESTRATOR_SENTINEL = "/var/lib/radiobox/reclaim/forcestop.request"

PRELUDE = r'''
systemctl() { echo "systemctl $*" >> "$EVENTS"; if [ -e "$SENTINEL_FILE" ]; then echo present >> "$EVENTS"; fi; }
export -f systemctl
'''


def unit_value(text: str, key: str) -> str:
    match = re.search(rf"^{key}=(.+)$", text, re.MULTILINE)
    assert match, f"{key}= missing"
    return match.group(1).strip()


class ForceStopPathTriggerRestartTests(unittest.TestCase):
    # spec: spotify-degraded-stop/degraded-stop-force-stops-the-speaker
    # spec: spotify-degraded-stop/orchestrator-signals-the-host-trigger-which-restarts-librespot
    def test_path_unit_fires_oneshot_which_restarts_librespot_and_consumes_sentinel(self):
        # The .path unit watches the orchestrator's sentinel and fires the oneshot.
        path_text = PATH_UNIT.read_text()
        self.assertEqual(unit_value(path_text, "PathExists"), ORCHESTRATOR_SENTINEL)
        self.assertEqual(
            unit_value(path_text, "Unit"), "radiobox-librespot-forcestop.service"
        )
        # ... the oneshot runs the force-stop script.
        service_text = SERVICE_UNIT.read_text()
        self.assertEqual(unit_value(service_text, "Type"), "oneshot")
        self.assertTrue(
            unit_value(service_text, "ExecStart").endswith(
                "/radiobox-librespot-forcestop.sh"
            )
        )
        self.assertIn(f'SENTINEL="{ORCHESTRATOR_SENTINEL}"', SCRIPT.read_text())

        # Running the oneshot restarts librespot, then removes the sentinel.
        tmp = Path(tempfile.mkdtemp())
        root = tmp / "radiobox"
        (root / "reclaim").mkdir(parents=True)
        sentinel = root / "reclaim/forcestop.request"
        sentinel.write_text("1\n")
        script = tmp / "forcestop.sh"
        script.write_text(SCRIPT.read_text().replace("/var/lib/radiobox", str(root)))
        events = tmp / "events"
        events.touch()
        env = dict(os.environ, EVENTS=str(events), SENTINEL_FILE=str(sentinel))
        proc = subprocess.run(
            ["bash", "-c", PRELUDE + f'bash "{script}"'],
            env=env, capture_output=True, text=True, timeout=30,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        # Restart ran while the sentinel was still there (consumed AFTER running).
        self.assertEqual(
            events.read_text().splitlines(),
            ["systemctl restart radiobox-librespot.service", "present"],
        )
        self.assertFalse(sentinel.exists(), "oneshot must consume the sentinel")


if __name__ == "__main__":
    unittest.main()
