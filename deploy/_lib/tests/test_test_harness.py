"""Run from repo root: python3 -m unittest deploy._lib.tests.test_test_harness"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
# Exactly the tag line scripts/spec_trace.py writes above a linked test.
SPEC_TAG = re.compile(r"^\s*(//|#)\s*spec:\s*[a-z0-9-]+/[a-z0-9-]+\s*$")


class DeployHarnessTests(unittest.TestCase):
    def test_local_stage_does_not_reference_removed_vm_tests(self):
        script = (REPO_ROOT / "deploy/test-all.sh").read_text()
        self.assertNotIn("deploy/vm/tests", script)

    def test_test_all_does_not_use_mapfile(self):
        script = (REPO_ROOT / "deploy/test-all.sh").read_text()
        self.assertNotIn("mapfile", script)

    def test_removed_vm_provider_is_gone_everywhere(self):
        # 11-D (flag 9): the old disposable-VM provider is deleted outright.
        # The word is assembled so this guard does not trip its own grep.
        word = "li" + "ma"
        roots = [REPO_ROOT / "deploy", REPO_ROOT / "docs"]
        files = [REPO_ROOT / "Makefile", REPO_ROOT / "CLAUDE.md"]
        for root in roots:
            files.extend(p for p in root.rglob("*") if p.is_file())
        offenders = []
        for path in files:
            if "__pycache__" in path.parts or "archive" in path.parts:
                continue
            try:
                text = path.read_text()
            except (UnicodeDecodeError, OSError):
                continue
            # A spec-traceability tag names a scenario by its slug, and one
            # test-harness scenario's slug contains the word. The tag is a
            # pointer to the spec, not a use of the provider.
            text = "\n".join(
                line for line in text.splitlines() if not SPEC_TAG.match(line)
            )
            if word in text.lower():
                offenders.append(str(path.relative_to(REPO_ROOT)))
        self.assertEqual([], offenders)

    def test_from_scratch_target_is_deploy_vm_then_test_all(self):
        makefile = (REPO_ROOT / "Makefile").read_text()
        recipe = makefile.split("\ntest-from-scratch-deployment:", 1)[1].split("\n\n", 1)[0]
        self.assertNotIn("test-from-scratch.sh", recipe)
        self.assertIn("deploy-vm", recipe)
        self.assertIn("test-all", recipe)
        self.assertFalse((REPO_ROOT / "deploy/test-from-scratch.sh").exists())

    def test_remote_sh_resolves_ssh_when_provider_unset(self):
        import subprocess

        out = subprocess.run(
            [
                "bash",
                "-c",
                "set -euo pipefail; unset VM_PROVIDER; VM_HOST=h VM_USER=u; "
                "source deploy/lib/remote.sh; load_vm_target_from_env; "
                'echo "$VM_PROVIDER:$VM_PORT"',
            ],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
        )
        self.assertEqual(0, out.returncode, out.stderr)
        self.assertEqual("ssh:22", out.stdout.strip())

    def test_vm_deploy_wrapper_targets_vm_inventory(self):
        script_path = REPO_ROOT / "deploy/fusion/deploy.sh"
        script = script_path.read_text()

        self.assertTrue(script_path.exists())
        self.assertIn("VM_HOST", script)
        self.assertIn("radiobox-vm", script)
        self.assertIn("VM_OLLAMA_BASE_URL", script)
        self.assertIn("ollama_base_url=$ollama_base_url", script)
        self.assertIn("DEPLOY_VM_SKIP_HEALTH", script)
        self.assertIn("DEPLOY_VM_RUN_VERIFY", script)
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
