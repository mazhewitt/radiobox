"""Run from repo root: python3 -m unittest deploy._lib.tests.test_satellite_defaults"""

from __future__ import annotations

import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]


class WakewordDefaultTests(unittest.TestCase):
    def test_setup_defaults_enable_wakeword(self):
        script = (REPO_ROOT / "deploy/satellite/setup.sh").read_text()
        self.assertIn(
            "printf '%s=%q\\n' 'RADIOBOX_WAKE_ENABLED' 'true' >> \"$tmp\"",
            script,
        )

    def test_setup_forwards_wakeword_override_keys(self):
        script = (REPO_ROOT / "deploy/satellite/setup.sh").read_text()
        forwarding_block = next(
            line for line in script.splitlines() if line.startswith("  for key in ")
        )
        for key in (
            "RADIOBOX_WAKE_MODEL",
            "RADIOBOX_WAKE_CAPTURE_MS",
            "RADIOBOX_WAKE_CAPTURE_DEVICE",
            "RADIOBOX_WAKE_INPUT",
            "RADIOBOX_WAKE_FIXTURE_PATH",
            "RADIOBOX_WAKE_STOP_FIXTURE_PATH",
            "RADIOBOX_WAKE_EARCON_DEVICE",
            "RADIOBOX_WAKE_ENABLED",
            "RADIOBOX_WAKE_CONFIDENCE",
        ):
            self.assertIn(key, forwarding_block)

    def test_provision_defaults_enable_wakeword(self):
        script = (REPO_ROOT / "deploy/satellite/provision-guest.sh").read_text()
        self.assertIn(
            'RADIOBOX_WAKE_ENABLED="${RADIOBOX_WAKE_ENABLED:-true}"',
            script,
        )


if __name__ == "__main__":
    unittest.main()