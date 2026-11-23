"""Run from repo root: python3 -m unittest deploy._lib.tests.test_forcestop_script_cooldown

Behavioural proof for spotify-degraded-stop: a second force-stop sentinel inside
the host oneshot's cooldown window must not restart radiobox-librespot again.
The real script is run with its /var/lib/radiobox paths rewritten into a temp
dir (a copy; the shipped script is untouched) and systemctl replaced by an
exported bash function that records each restart.
"""

from __future__ import annotations

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
SCRIPT = (
    REPO_ROOT / "deploy/ansible/roles/env_rendering/files/radiobox-librespot-forcestop.sh"
)

PRELUDE = r'''
systemctl() { echo "systemctl $*" >> "$EVENTS"; }
export -f systemctl
'''


class ForceStopScriptCooldownTests(unittest.TestCase):
    # spec: spotify-degraded-stop/repeated-stops-within-the-cooldown-do-not-restart-twice
    def test_second_sentinel_within_cooldown_does_not_restart_again(self):
        tmp = Path(tempfile.mkdtemp())
        root = tmp / "radiobox"
        (root / "reclaim").mkdir(parents=True)
        sentinel = root / "reclaim/forcestop.request"
        script = tmp / "forcestop.sh"
        script.write_text(SCRIPT.read_text().replace("/var/lib/radiobox", str(root)))
        events = tmp / "events"
        events.touch()
        env = dict(os.environ, EVENTS=str(events))

        def fire():
            sentinel.write_text("1\n")
            proc = subprocess.run(
                ["bash", "-c", PRELUDE + f'bash "{script}"'],
                env=env, capture_output=True, text=True, timeout=30,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertFalse(sentinel.exists(), "sentinel must be consumed")
            return proc

        fire()
        self.assertEqual(
            events.read_text().splitlines(),
            ["systemctl restart radiobox-librespot.service"],
        )
        second = fire()
        # Still exactly one restart: the second stop fell inside the cooldown.
        self.assertEqual(
            events.read_text().splitlines(),
            ["systemctl restart radiobox-librespot.service"],
        )
        self.assertIn("within cooldown", second.stdout)


if __name__ == "__main__":
    unittest.main()
