"""Run from repo root: python3 -m unittest deploy._lib.tests.test_turn_audit_role_idempotent_reload_guard

The macstudio_turn_audit role is idempotent: a second run with no source or
config change reports no changes and does not bootout/bootstrap the
LaunchDaemon. That rests on these wiring facts, checked here:

- EVERY task in the install path (install_package.yml, install_plist.yml) is
  of a kind that reports no change on a no-op run: a declarative module
  (homebrew state=present, file state=directory / ownership, template) with
  no `force`, a `changed_when: false` probe, a set_fact, the rsync whose
  change is read from its itemized output, or a task gated on the source
  having changed. A task of any other kind fails the test until it is
  classified here;
- the two "changed" flags come only from real changes (the plist template's
  own `changed`, and rsync's itemized output for the package source), and
  each is a single whole-value Jinja expression, so Ansible types it as a
  boolean rather than a "False" string;
- reload_service.yml ends the play when neither flag is set, BEFORE the
  bootout and bootstrap tasks, and main.yml imports it after both installs.

The role is never run (deploy tests never run a playbook); these are
dependency-free text assertions, matching the other deploy tests (PyYAML is
not available to the system python that runs this suite).
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
TASKS = REPO_ROOT / "deploy/ansible/roles/macstudio_turn_audit/tasks"

SOURCE_GATE = "when: turn_audit_source_copy_changed"


def _tasks(name: str) -> list[str]:
    """Split a flat task file into one text block per top-level task."""
    text = (TASKS / name).read_text()
    return [b for b in re.split(r"(?m)^(?=- name:)", text) if b.startswith("- name:")]


def _task_with(name: str, needle: str) -> str:
    matches = [t for t in _tasks(name) if needle in t]
    assert len(matches) == 1, f"{name}: expected one task containing {needle!r}, got {len(matches)}"
    return matches[0]


def _module(task: str) -> str:
    """The task's module: the first two-space-indented `ns.coll.module:` key."""
    found = re.search(r"(?m)^  ([a-z_]+\.[a-z_]+\.[a-z_]+):", task)
    assert found, f"no fully-qualified module in task:\n{task}"
    return found.group(1)


def _code(task: str) -> str:
    """The task without its comment lines (comments mention other tasks' keys)."""
    return "\n".join(l for l in task.splitlines() if not l.lstrip().startswith("#"))


class TurnAuditRoleIdempotentReloadGuardTests(unittest.TestCase):
    def _assert_no_change_on_noop_run(self, file: str, task: str) -> None:
        code = _code(task)
        module = _module(task)
        where = f"{file}: {module} task can report a change on a no-op run:\n{task}"
        self.assertNotRegex(code, r"(?m)^\s+force:\s*(true|yes)", where)
        if SOURCE_GATE in code:
            return  # runs only when the source really changed
        for value in re.findall(r"(?m)^\s+changed_when:[ \t]*(.*?)[ \t]*$", code):
            self.assertEqual(value, "false", where)
        if module == "ansible.builtin.command":
            self.assertRegex(code, r"(?m)^\s+changed_when:\s*false\s*$", where)
        elif module == "ansible.builtin.set_fact":
            pass  # set_fact never reports a change
        elif module == "community.general.homebrew":
            self.assertRegex(code, r"(?m)^\s+state:\s*present\s*$", where)
            self.assertNotRegex(code, r"update_homebrew|upgrade_all|state:\s*(latest|upgraded)", where)
        elif module == "ansible.builtin.file":
            # Declarative only: a directory, or an ownership fix; never touch/absent.
            self.assertNotRegex(code, r"state:\s*(touch|absent|hard|link)", where)
            self.assertNotIn("modification_time", code, where)
            self.assertNotIn("access_time", code, where)
        elif module == "ansible.builtin.template":
            self.assertRegex(code, r"(?m)^\s+register:\s*turn_audit_plist_install\s*$", where)
        elif module == "ansible.posix.synchronize":
            # Its own result is what decides the source flag; keep rsync
            # preserving times (archive default) so a no-op run itemizes nothing.
            self.assertRegex(code, r"(?m)^\s+register:\s*turn_audit_source_copy\s*$", where)
            self.assertNotRegex(code, r"(?m)^\s+(archive|times):\s*(false|no)", where)
            self.assertNotIn("--checksum", code, where)
            self.assertNotIn("--ignore-times", code, where)
        else:
            self.fail(f"{file}: unclassified task kind {module}; decide whether a no-op run reports a change:\n{task}")

    # spec: turn-audit/role-is-idempotent
    def test_second_run_without_changes_reports_none_and_skips_launchd_reload(self):
        # main.yml: reload runs after both installs that set its flags, and the
        # role is exactly these three files (no other task file can add changes).
        main = (TASKS / "main.yml").read_text()
        order = [main.index(f) for f in ("install_package.yml", "install_plist.yml", "reload_service.yml")]
        self.assertEqual(order, sorted(order), "reload_service must be imported after both installs")
        self.assertEqual(len(re.findall(r"import_tasks:|include_tasks:", main)), 3)
        self.assertEqual(
            sorted(p.name for p in TASKS.glob("*.yml")),
            ["install_package.yml", "install_plist.yml", "main.yml", "reload_service.yml"],
        )

        # Every install task reports no change on a no-op run. The ones that can
        # (homebrew, the two directory tasks, the ownership fix, the rsync, the
        # template) are named so that dropping one from the loop is visible.
        seen = set()
        for file in ("install_package.yml", "install_plist.yml"):
            tasks = _tasks(file)
            self.assertTrue(tasks, file)
            for task in tasks:
                self._assert_no_change_on_noop_run(file, task)
                seen.add(_module(task))
        self.assertTrue(
            {
                "community.general.homebrew",
                "ansible.builtin.file",
                "ansible.posix.synchronize",
                "ansible.builtin.template",
                "ansible.builtin.command",
            }
            <= seen,
            seen,
        )
        self.assertIn("community.general.homebrew", _module(_task_with("install_package.yml", "name: ffmpeg")))
        self.assertEqual(
            len([t for t in _tasks("install_package.yml") if _module(t) == "ansible.builtin.file"]), 3
        )
        ownership = _task_with("install_package.yml", "Fix ownership after the rsync")
        self.assertIn("recurse: true", ownership)
        self.assertNotIn("mode:", ownership)
        # The only always-changed task is the venv sync, and it is source-gated.
        venv = _task_with("install_package.yml", "sync --extra transcribe")
        self.assertIn(SOURCE_GATE, venv)

        # Plist flag is the template task's own changed result, as one whole
        # Jinja expression (Ansible types it as a boolean, not a string).
        self.assertIn(
            'radiobox_turn_audit_plist_changed: "{{ turn_audit_plist_install.changed }}"',
            _task_with("install_plist.yml", "radiobox_turn_audit_plist_changed"),
        )

        # Package flag is derived from rsync's itemized output (empty on a no-op run).
        rsync = _task_with("install_package.yml", "ansible.posix.synchronize:")
        self.assertIn('"--itemize-changes"', rsync)
        source_flag = _task_with("install_package.yml", "turn_audit_source_copy_changed: >-")
        self.assertRegex(
            source_flag,
            r"turn_audit_source_copy_changed: >-\n\s+\{\{ \(turn_audit_source_copy\.stdout_lines "
            r"\| default\(\[\]\) \| length\) > 0 \}\}\n*$",
        )
        self.assertIn(
            'radiobox_turn_audit_package_changed: "{{ turn_audit_source_copy_changed }}"',
            _task_with("install_package.yml", "radiobox_turn_audit_package_changed"),
        )

        # reload_service: end_play guard on both flags comes before bootout/bootstrap.
        reload_tasks = _tasks("reload_service.yml")
        guard = reload_tasks[0]
        self.assertIn("ansible.builtin.meta: end_play", guard)
        self.assertIn("- not radiobox_turn_audit_package_changed", guard)
        self.assertIn("- not radiobox_turn_audit_plist_changed", guard)
        later = "".join(reload_tasks[1:])
        self.assertIn("launchctl bootout", later)
        self.assertIn("launchctl bootstrap", later)
        self.assertNotIn("launchctl", guard)


if __name__ == "__main__":
    unittest.main()
