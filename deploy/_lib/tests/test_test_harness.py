"""Run from repo root: python3 -m unittest deploy._lib.tests.test_test_harness"""

from __future__ import annotations

import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]


class DeployHarnessTests(unittest.TestCase):
    def test_local_stage_does_not_reference_removed_vm_tests(self):
        script = (REPO_ROOT / "deploy/test-all.sh").read_text()
        self.assertNotIn("deploy/vm/tests", script)

    def test_test_all_does_not_use_mapfile(self):
        script = (REPO_ROOT / "deploy/test-all.sh").read_text()
        self.assertNotIn("mapfile", script)

    def test_test_all_does_not_invoke_lima(self):
        script = (REPO_ROOT / "deploy/test-all.sh").read_text()
        self.assertNotIn("run_lima", script)
        self.assertNotIn("limactl", script)
        self.assertNotIn("LIMA_KEEP_INSTANCE", script)
        self.assertNotIn("LIMA_REBUILD_IMAGES", script)

    def test_from_scratch_disables_wakeword_in_temporary_extra_vars(self):
        script = (REPO_ROOT / "deploy/test-from-scratch.sh").read_text()
        self.assertIn('append_yaml_var "$file" "wake_enabled" "false"', script)

    def test_from_scratch_uses_null_audio(self):
        script = (REPO_ROOT / "deploy/test-from-scratch.sh").read_text()
        self.assertIn("LIMA_AUDIO_DEVICE=''", script)

    def test_utm_deploy_wrapper_targets_utm_inventory(self):
        script_path = REPO_ROOT / "deploy/utm/deploy.sh"
        script = script_path.read_text()

        self.assertTrue(script_path.exists())
        self.assertIn("UTM_VM_HOST", script)
        self.assertNotIn("RADIOBOX_LIMA_SSH_HOST", script)
        self.assertNotIn("RADIOBOX_LIMA_SSH_PORT", script)
        self.assertNotIn("RADIOBOX_LIMA_SSH_USER", script)
        self.assertIn("radiobox-vm", script)
        self.assertIn("UTM_OLLAMA_BASE_URL", script)
        self.assertIn("ollama_base_url=$ollama_base_url", script)
        self.assertIn("DEPLOY_UTM_SKIP_HEALTH", script)
        self.assertIn("DEPLOY_UTM_RUN_VERIFY", script)
        self.assertIn("deploy/satellite/health-check.sh", script)
        self.assertIn("mode=\"deploy\"", script)
        self.assertIn("remote_has_radiobox_stack", script)
        self.assertIn("selected_playbook=\"update.yml\"", script)
        self.assertIn("selected_playbook=\"bootstrap.yml\"", script)
        self.assertIn("bootstrap.yml", script)
        self.assertIn("update.yml", script)
        self.assertIn("verify.yml", script)
        self.assertIn("health)", script)
        self.assertIn("ANSIBLE_LOCAL_TEMP", script)
        self.assertIn("ANSIBLE_SSH_CONTROL_PATH_DIR", script)


if __name__ == "__main__":
    unittest.main()
