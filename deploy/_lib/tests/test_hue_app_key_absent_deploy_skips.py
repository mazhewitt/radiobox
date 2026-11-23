"""Run from repo root: python3 -m unittest deploy._lib.tests.test_hue_app_key_absent_deploy_skips

Guards pi-deployment "Deploy without a configured app_key does not fail":
when no Hue app_key is in the inventory, the deploy completes and leaves any
existing on-host app_key file untouched.

Text assertions over the Ansible tree (no playbook run, per deploy/TESTING.md):
- the only task that writes the app_key file is skipped unless hue_app_key
  (and hue_bridge_ip) are defined and non-empty;
- no task removes or blanks the app_key file;
- nothing else in the deploy tree dereferences hue_app_key / hue_bridge_ip
  unguarded (an undefined variable would fail the deploy), and no fail/assert
  task demands the key.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
ANSIBLE = REPO_ROOT / "deploy/ansible"
ENV_TASKS = ANSIBLE / "roles/env_rendering/tasks/main.yml"

KEY_PATH_MARKERS = ("hue-app-key", "radiobox_hue_app_key_path")
KEY_VARS = ("hue_app_key", "hue_bridge_ip")


def _tasks(text: str) -> list[str]:
    """Split a flat task file into one text block per top-level task."""
    text = re.sub(r"(?m)^\s*#.*\n", "", text)
    parts = re.split(r"(?m)^(?=- name:)", text)
    return [p for p in parts if p.startswith("- name:")]


def _all_task_blocks() -> list[tuple[Path, str]]:
    blocks = []
    for path in sorted(ANSIBLE.rglob("*.yml")):
        if ".sops." in path.name:
            continue
        for block in _tasks(path.read_text()):
            blocks.append((path, block))
    return blocks


def _when_conditions(block: str) -> list[str]:
    m = re.search(r"(?m)^  when:\n((?:    - .*\n)+)", block)
    if not m:
        return []
    return [line.strip()[2:].strip() for line in m.group(1).splitlines()]


class HueAppKeyAbsentDeployTests(unittest.TestCase):
    # spec: pi-deployment/deploy-without-a-configured-app-key-does-not-fail
    def test_writer_task_is_skipped_when_key_unset(self):
        writers = [
            b for b in _tasks(ENV_TASKS.read_text())
            if re.search(r"(?m)^    dest:.*(" + "|".join(KEY_PATH_MARKERS) + ")", b)
        ]
        self.assertEqual(len(writers), 1, "expected exactly one app_key writer task")
        conds = _when_conditions(writers[0])
        for required in (
            "hue_app_key is defined",
            "hue_app_key | length > 0",
            "hue_bridge_ip is defined",
            "hue_bridge_ip | length > 0",
        ):
            self.assertIn(required, conds)

    # spec: pi-deployment/deploy-without-a-configured-app-key-does-not-fail
    def test_no_task_removes_or_overwrites_existing_key_file(self):
        for path, block in _all_task_blocks():
            if not any(m in block for m in KEY_PATH_MARKERS):
                continue
            self.assertNotRegex(
                block, r"state:\s*absent", f"{path} removes the app_key file"
            )
            conds = _when_conditions(block)
            self.assertIn(
                "hue_app_key is defined",
                conds,
                f"{path}: task touching the app_key file runs without a key",
            )

    # spec: pi-deployment/deploy-without-a-configured-app-key-does-not-fail
    def test_nothing_requires_the_key_to_be_set(self):
        for path in sorted(ANSIBLE.rglob("*")):
            if not path.is_file() or ".sops." in path.name:
                continue
            if path.suffix not in (".yml", ".yaml", ".j2"):
                continue
            text = path.read_text()
            if path.suffix == ".j2":
                for var in KEY_VARS:
                    self.assertNotRegex(
                        text, rf"\b{var}\b", f"{path} dereferences {var}"
                    )
                continue
            for block in _tasks(text):
                uses = any(re.search(rf"\b{v}\b", block) for v in KEY_VARS)
                if not uses:
                    continue
                self.assertNotRegex(
                    block,
                    r"(?m)^  (ansible\.builtin\.)?(fail|assert):",
                    f"{path}: a fail/assert task demands the Hue key",
                )
                self.assertIn(
                    "hue_app_key is defined",
                    _when_conditions(block),
                    f"{path}: unguarded use of the Hue key vars",
                )


if __name__ == "__main__":
    unittest.main()
