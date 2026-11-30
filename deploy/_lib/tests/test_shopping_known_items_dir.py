"""Run from repo root: python3 -m unittest deploy._lib.tests.test_shopping_known_items_dir

shopping-item-check-ask-again (.scratch/shopping-list-mishearing/02, unit B):
the orchestrator keeps the known shopping items in a state file under its own
bind mount, /var/lib/radiobox/shopping. Rootful podman will not create a
missing bind-mount source, so the host directory must be created by an
ungated env_rendering task (a role update.yml runs, so an ordinary update
creates it) or the orchestrator fails to start. The path setting is rendered
into orchestrator.env beside the other item-check settings.

Kept dependency-free (textual parse, no pyyaml) like the other deploy tests.
"""

from __future__ import annotations

import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]

ENV_RENDERING_TASKS = REPO_ROOT / "deploy/ansible/roles/env_rendering/tasks/main.yml"
ORCHESTRATOR_QUADLET = (
    REPO_ROOT
    / "deploy/ansible/roles/quadlet_install/templates/radiobox-orchestrator.container.j2"
)
ORCHESTRATOR_ENV = (
    REPO_ROOT / "deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2"
)
UPDATE_PLAYBOOK = REPO_ROOT / "deploy/ansible/update.yml"

DIR_TASK_NAME = "shopping-item-check — ensure shopping state directory exists"
HUE_DIR_TASK_NAME = "Ensure Hue state directory exists"


def task_block(name: str) -> list[str]:
    """The lines of the env_rendering task named `name`, up to the next one."""
    lines = ENV_RENDERING_TASKS.read_text().splitlines()
    for i, line in enumerate(lines):
        if line.lstrip().startswith("- name:") and name in line:
            block = [line]
            for rest in lines[i + 1 :]:
                if rest.lstrip().startswith("- name:"):
                    break
                block.append(rest)
            return block
    raise AssertionError(f"task not found in env_rendering/tasks/main.yml: {name!r}")


class ShoppingKnownItemsDirTests(unittest.TestCase):
    def test_orchestrator_bind_mounts_the_shopping_dir_unconditionally(self):
        quadlet = ORCHESTRATOR_QUADLET.read_text()
        self.assertIn(
            "Volume=/var/lib/radiobox/shopping:/var/lib/radiobox/shopping:Z", quadlet
        )
        for line in quadlet.splitlines():
            if line.strip().startswith("Volume=/var/lib/radiobox/shopping"):
                self.assertNotIn("{%", line)

    def test_the_dir_is_created_ungated_like_the_hue_dir(self):
        block = task_block(DIR_TASK_NAME)
        text = "\n".join(block)
        self.assertIn('path: "{{ radiobox_lib_dir }}/shopping"', text)
        self.assertIn("state: directory", text)
        self.assertEqual([l for l in block if l.lstrip().startswith("when:")], [])
        # Same owner and mode as the Hue state dir (also orchestrator-written).
        hue = "\n".join(task_block(HUE_DIR_TASK_NAME))
        for key in ("owner:", "group:", "mode:"):
            want = [l.strip() for l in hue.splitlines() if l.strip().startswith(key)]
            got = [l.strip() for l in block if l.strip().startswith(key)]
            self.assertEqual(got, want, key)

    def test_an_ordinary_update_runs_the_role_that_creates_it(self):
        self.assertIn("- role: env_rendering", UPDATE_PLAYBOOK.read_text())

    def test_the_known_items_path_is_rendered_with_its_default(self):
        self.assertIn(
            "RADIOBOX_SHOPPING_KNOWN_ITEMS_PATH={{ radiobox_shopping_known_items_path"
            " | default('/var/lib/radiobox/shopping/known-items.txt') }}",
            ORCHESTRATOR_ENV.read_text(),
        )


if __name__ == "__main__":
    unittest.main()
