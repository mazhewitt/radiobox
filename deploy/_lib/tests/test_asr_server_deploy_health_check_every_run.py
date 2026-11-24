"""Run from repo root: python3 -m unittest deploy._lib.tests.test_asr_server_deploy_health_check_every_run

The macstudio_asr_server role verifies the listener on EVERY run, including a
no-change run: no task before health_check.yml ends the play, the launchctl
bootout/bootstrap pair is guarded by the three change flags instead, and
health_check.yml keeps its unconditional port wait and PID check.

The role is never run; these are dependency-free text assertions (no PyYAML
on the system python), matching the other deploy tests.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
TASKS = REPO_ROOT / "deploy/ansible/roles/macstudio_asr_server/tasks"
FLAGS = (
    "radiobox_asr_binary_changed",
    "radiobox_asr_model_changed",
    "radiobox_asr_plist_changed",
)
IMPORT_ORDER = [
    "install_binary.yml",
    "install_model.yml",
    "install_plist.yml",
    "reload_service.yml",
    "health_check.yml",
]


def _code(text: str) -> str:
    return "\n".join(l for l in text.splitlines() if not l.lstrip().startswith("#"))


def _tasks(name: str) -> list[str]:
    text = _code((TASKS / name).read_text())
    return [b for b in re.split(r"(?m)^(?=- name:)", text) if b.startswith("- name:")]


def _task_with(name: str, needle: str) -> str:
    matches = [t for t in _tasks(name) if needle in t]
    assert len(matches) == 1, f"{name}: expected one task containing {needle!r}, got {len(matches)}"
    return matches[0]


def _when(task: str) -> str:
    """The task's `when:` value (inline or list form), or '' if none."""
    m = re.search(r"(?m)^  when:(.*(?:\n    .*)*)", task)
    return m.group(1) if m else ""


class AsrServerHealthCheckEveryRunTests(unittest.TestCase):
    # spec: asr-server/ansible-deploy-is-idempotent-and-verifies-the-listener
    def test_health_check_runs_on_every_run_and_reload_is_guarded(self) -> None:
        imports = re.findall(r"import_tasks:\s*(\S+)", _code((TASKS / "main.yml").read_text()))
        self.assertEqual(imports, IMPORT_ORDER)

        for task in _tasks("main.yml"):
            if "health_check.yml" in task:
                self.assertEqual(_when(task), "", "health_check import must be unconditional")

        for name in IMPORT_ORDER:
            self.assertNotRegex(
                _code((TASKS / name).read_text()),
                r"meta:\s*end_play",
                f"{name}: end_play would skip health_check on a no-change run",
            )

        for needle in ("launchctl bootout", "launchctl bootstrap"):
            when = _when(_task_with("reload_service.yml", needle))
            for flag in FLAGS:
                self.assertIn(flag, when, f"{needle} task must be guarded by {flag}")
            self.assertNotIn("not ", when, f"{needle} must run when a flag is set")

        wait = _task_with("health_check.yml", "ansible.builtin.wait_for:")
        self.assertRegex(wait, r"(?m)^\s+timeout:\s*300\s*$")
        pid = _task_with("health_check.yml", "launchctl print")
        self.assertIn("failed_when: asr_pid.stdout | trim | length == 0", pid)
        for task in _tasks("health_check.yml"):
            self.assertEqual(_when(task), "", f"health_check task must not be conditional:\n{task}")


if __name__ == "__main__":
    unittest.main()
