"""Run from repo root: python3 -m unittest deploy._lib.tests.test_test_harness"""

from __future__ import annotations

import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]


class DeployHarnessTests(unittest.TestCase):
    def test_local_stage_does_not_reference_removed_vm_tests(self):
        script = (REPO_ROOT / "deploy/test-all.sh").read_text()
        self.assertNotIn("deploy/vm/tests", script)

    def test_lima_stage_does_not_use_mapfile(self):
        script = (REPO_ROOT / "deploy/test-all.sh").read_text()
        self.assertNotIn("mapfile", script)

    def test_lima_stage_disables_wakeword_in_temporary_extra_vars(self):
        script = (REPO_ROOT / "deploy/test-all.sh").read_text()
        self.assertIn('append_yaml_var "$file" "wake_enabled" "false"', script)


if __name__ == "__main__":
    unittest.main()