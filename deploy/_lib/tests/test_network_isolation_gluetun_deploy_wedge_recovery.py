"""Run from repo root:
python3 -m unittest deploy._lib.tests.test_network_isolation_gluetun_deploy_wedge_recovery

Structural guard for the deploy-time gluetun wedge recovery in
service_lifecycle: when the first health wait times out, the deploy recreates
gluetun once, re-waits for the control-server health endpoint, and carries on
with the rest of the play without operator intervention.

Kept dependency-free (textual parse, no pyyaml) to match the other deploy
tests run via `python3 -m unittest discover`.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]

LIFECYCLE_TASKS = REPO_ROOT / "deploy/ansible/roles/service_lifecycle/tasks/main.yml"

HEALTH_ENDPOINT = "http://127.0.0.1:9999/"


def parse_tasks(text: str) -> list[tuple[str, str]]:
    """Split a flat tasks file into [(name, body)] on top-level `- name:`."""
    tasks: list[tuple[str, str]] = []
    for chunk in re.split(r"(?m)^- name: ", text)[1:]:
        name, _, body = chunk.partition("\n")
        tasks.append((name.strip(), body))
    return tasks


def task_index(tasks: list[tuple[str, str]], name: str) -> int:
    for i, (task_name, _) in enumerate(tasks):
        if task_name == name:
            return i
    raise AssertionError(f"task {name!r} not found in {LIFECYCLE_TASKS}")


def field(body: str, key: str) -> str | None:
    match = re.search(rf"(?m)^  {re.escape(key)}:\s*(.+)$", body)
    return match.group(1).strip() if match else None


class GluetunDeployWedgeRecoveryTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tasks = parse_tasks(LIFECYCLE_TASKS.read_text())
        self.first = task_index(self.tasks, "Wait for Gluetun health endpoint (first attempt)")
        self.recreate = task_index(self.tasks, "Recreate Gluetun if first health wait timed out")
        self.rewait = task_index(self.tasks, "Re-wait for Gluetun health endpoint after recreate")
        self.outcome = task_index(self.tasks, "Record Gluetun health outcome")

    # spec: network-isolation/transient-gluetun-wedge-during-deploy-is-recovered-automatically
    def test_transient_wedge_is_recreated_once_rewaited_and_deploy_continues(self) -> None:
        first_body = self.tasks[self.first][1]
        recreate_body = self.tasks[self.recreate][1]
        rewait_body = self.tasks[self.rewait][1]
        outcome_body = self.tasks[self.outcome][1]

        # WHEN: the first wait is a bounded window against the health endpoint
        # whose timeout does not fail the play.
        self.assertIn(HEALTH_ENDPOINT, first_body)
        self.assertEqual(field(first_body, "register"), "gluetun_ready")
        self.assertEqual(field(first_body, "until"), "gluetun_ready.rc == 0")
        self.assertIsNotNone(field(first_body, "retries"))
        self.assertEqual(field(first_body, "failed_when"), "false")

        # THEN: recreate once (a single shell task, no retry loop), only when
        # the first window timed out, and never aborting the play.
        self.assertLess(self.first, self.recreate)
        self.assertEqual(field(recreate_body, "when"), "gluetun_ready.rc != 0")
        self.assertIn("systemctl restart radiobox-gluetun", recreate_body)
        self.assertIn("systemctl reset-failed radiobox-gluetun", recreate_body)
        self.assertIsNone(field(recreate_body, "retries"))
        self.assertIsNone(field(recreate_body, "loop"))
        self.assertEqual(field(recreate_body, "failed_when"), "false")
        restarts = [
            n for n, b in self.tasks if "systemctl restart radiobox-gluetun" in b
        ]
        self.assertEqual(restarts, [self.tasks[self.recreate][0]])

        # THEN: re-wait for the control-server health endpoint after recreate.
        self.assertLess(self.recreate, self.rewait)
        self.assertIn(HEALTH_ENDPOINT, rewait_body)
        self.assertEqual(field(rewait_body, "when"), "gluetun_ready.rc != 0")
        self.assertEqual(field(rewait_body, "until"), "gluetun_ready_retry.rc == 0")
        self.assertIsNotNone(field(rewait_body, "retries"))
        self.assertEqual(field(rewait_body, "failed_when"), "false")

        # AND: a healthy re-wait counts as healthy, and the play goes on to the
        # rest of the stack with nothing after the gate conditioned on health
        # or stopping the play.
        self.assertLess(self.rewait, self.outcome)
        self.assertIn("gluetun_ready_retry.rc", outcome_body)
        self.assertIn("gluetun_healthy:", outcome_body)
        later = self.tasks[self.outcome + 1 :]
        self.assertTrue(later, "deploy has no tasks after the gluetun gate")
        for name, body in later:
            self.assertNotRegex(body, r"ansible\.builtin\.(fail|meta)\b", name)
            self.assertNotIn("end_play", body, name)
            when = field(body, "when") or ""
            if "gluetun_healthy" in when:
                self.assertTrue(when.startswith("not "), name)
        self.assertTrue(
            any("bbc netns" in name for name, _ in later),
            "deploy does not continue to the bbc netns binding",
        )


if __name__ == "__main__":
    unittest.main()
