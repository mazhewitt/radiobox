"""Run from repo root: python3 -m unittest deploy._lib.tests.test_reclaim_sentinel_dir

Regression guard for the from-scratch dev-VM bootstrap failure where the
orchestrator container could not start with:

    Error: statfs /var/lib/radiobox/reclaim: no such file or directory

Root cause: the orchestrator Quadlet bind-mounts /var/lib/radiobox/reclaim
UNCONDITIONALLY, but the Ansible task that creates that host directory was gated
on `librespot_enabled`. On hosts where librespot is disabled (the dev VM,
group_vars/laptop_vms.yml), the directory was never created and `podman run`
failed at startup. The mount source must exist on every host that runs the
orchestrator, so the directory task must NOT be gated.

Kept dependency-free (textual parse, no pyyaml) to match the other deploy tests
run via `python3 -m unittest discover`.
"""

from __future__ import annotations

import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]

ENV_RENDERING_TASKS = (
    REPO_ROOT / "deploy/ansible/roles/env_rendering/tasks/main.yml"
)
ORCHESTRATOR_QUADLET = (
    REPO_ROOT
    / "deploy/ansible/roles/quadlet_install/templates/radiobox-orchestrator.container.j2"
)

RECLAIM_DIR_TASK_NAME = (
    "reclaim-kitchen-spotify-speaker — ensure reclaim sentinel directory exists"
)


class ReclaimSentinelDirTests(unittest.TestCase):
    def _task_block(self, name: str) -> list[str]:
        """Return the lines of the task whose `- name:` matches `name`,
        up to (excluding) the next top-level `- name:` entry."""
        lines = ENV_RENDERING_TASKS.read_text().splitlines()
        start = None
        for i, line in enumerate(lines):
            if line.lstrip().startswith("- name:") and name in line:
                start = i
                break
        self.assertIsNotNone(
            start, f"task not found in env_rendering/tasks/main.yml: {name!r}"
        )
        block = [lines[start]]
        for line in lines[start + 1 :]:
            if line.lstrip().startswith("- name:"):
                break
            block.append(line)
        return block

    def test_orchestrator_mounts_reclaim_dir_unconditionally(self):
        """Precondition for this guard: the mount really is unconditional."""
        quadlet = ORCHESTRATOR_QUADLET.read_text()
        self.assertIn(
            "Volume=/var/lib/radiobox/reclaim:/var/lib/radiobox/reclaim:Z",
            quadlet,
        )
        # The Volume= line must not sit inside a Jinja {% if %} block.
        for line in quadlet.splitlines():
            if line.strip().startswith("Volume=/var/lib/radiobox/reclaim"):
                self.assertNotIn("{%", line)

    def test_reclaim_dir_creation_is_not_gated(self):
        block = self._task_block(RECLAIM_DIR_TASK_NAME)
        text = "\n".join(block)
        self.assertIn("state: directory", text)
        gate_lines = [
            line for line in block if line.lstrip().startswith("when:")
        ]
        self.assertEqual(
            gate_lines,
            [],
            msg=(
                "reclaim sentinel directory must be created on every orchestrator "
                "host; it is bind-mounted unconditionally so a `when:` gate "
                "(e.g. librespot_enabled) reintroduces the startup statfs failure. "
                f"Found: {gate_lines}"
            ),
        )


if __name__ == "__main__":
    unittest.main()
