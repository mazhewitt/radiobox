"""Run from repo root: python3 -m unittest deploy._lib.tests.test_satellite_defaults"""

from __future__ import annotations

import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]


class WakewordDefaultTests(unittest.TestCase):
    def test_ansible_template_defaults_enable_wakeword(self):
        script = (
            REPO_ROOT
            / "deploy/ansible/roles/env_rendering/templates/wakeword.env.j2"
        ).read_text()
        self.assertIn(
            "RADIOBOX_WAKE_ENABLED={{ wake_enabled | default('true') }}",
            script,
        )

    def test_ansible_template_contains_all_wakeword_keys(self):
        script = (
            REPO_ROOT
            / "deploy/ansible/roles/env_rendering/templates/wakeword.env.j2"
        ).read_text()
        for key in (
            "RADIOBOX_WAKE_MODEL=",
            "RADIOBOX_WAKE_CAPTURE_MS=",
            "RADIOBOX_WAKE_CAPTURE_DEVICE=",
            "RADIOBOX_WAKE_INPUT=",
            "RADIOBOX_WAKE_FIXTURE_PATH=",
            "RADIOBOX_WAKE_STOP_FIXTURE_PATH=",
            "RADIOBOX_ACK_DEVICE=",
            "RADIOBOX_WAKE_ENABLED=",
            "RADIOBOX_WAKE_CONFIDENCE=",
            "RADIOBOX_ACK_GRACE_MS=",
            "RADIOBOX_TICK_ENABLED=",
            "RADIOBOX_TICK_VOLUME_DB=",
            "RADIOBOX_WAKE_CLIPS_DIR=",
            "RADIOBOX_WAKE_CLIPS_URL=",
            "RADIOBOX_WAKE_CLIPS_MAX_MB=",
            "RADIOBOX_WAKE_CLIP_PREROLL_MS=",
        ):
            self.assertIn(key, script)


if __name__ == "__main__":
    unittest.main()