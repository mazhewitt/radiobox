# spec: network-isolation/verify-script-checks-source-and-generated-unit-presence
"""Run from repo root: python3 -m unittest deploy._lib.tests.test_network_isolation_verify_script_checks_source_and_generated_unit_presence

The verification role must report a failure with a diagnostic that says which
side failed: the Quadlet source (/etc/containers/systemd/<unit>.container,
installed by the quadlet_install role) or the generated service (journalctl /
podman logs), and that a unit which is not Quadlet generator output is named as
such.

Nothing offline runs a playbook (deploy/TESTING.md). Tasks are cut out of
deploy/ansible/roles/verification/tasks/main.yml by name and their keys parsed
(comment lines ignored, folded `>-` scalars joined), so a comment or a
neighbouring task cannot satisfy an assertion.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
VERIFY_ROLE = REPO_ROOT / "deploy/ansible/roles/verification/tasks/main.yml"
INSTALLING_ROLE = "quadlet_install"


def role_tasks() -> list[tuple[str, list[str]]]:
    """[(task name, non-comment body lines)] in file order."""
    text = VERIFY_ROLE.read_text()
    out = []
    for part in re.split(r"(?m)^- name: ", text)[1:]:
        first, _, body = part.partition("\n")
        lines = [ln for ln in body.splitlines() if not ln.lstrip().startswith("#")]
        # A task ends at the first top-level (unindented) line.
        kept = []
        for ln in lines:
            if ln and not ln.startswith(" "):
                break
            kept.append(ln)
        out.append((first.strip().strip('"'), kept))
    return out


def find_task(fragment: str) -> tuple[int, list[str]]:
    for i, (name, lines) in enumerate(role_tasks()):
        if fragment in name:
            return i, lines
    raise AssertionError(f"no verification task named like {fragment!r}")


def key_value(lines: list[str], key: str) -> str | None:
    """Value of `key:` at any indent; folded/literal scalars joined with spaces."""
    for idx, ln in enumerate(lines):
        m = re.match(rf"^(\s*){re.escape(key)}:\s*(.*)$", ln)
        if not m:
            continue
        indent, rest = len(m.group(1)), m.group(2).strip()
        if rest in (">-", ">", "|", "|-"):
            parts = []
            for cont in lines[idx + 1:]:
                if cont.strip() == "":
                    continue
                if len(cont) - len(cont.lstrip()) <= indent:
                    break
                parts.append(cont.strip())
            return " ".join(parts)
        return rest.strip('"').strip("'")
    return None


def next_task(index: int) -> tuple[str, list[str]]:
    return role_tasks()[index + 1]


class ServiceSideDiagnosticsTests(unittest.TestCase):
    def assert_register_then_assert(self, check_name: str, unit: str, var: str):
        i, check = find_task(check_name)
        self.assertEqual(key_value(check, "register"), var)
        self.assertEqual(key_value(check, "failed_when"), "false",
                         f"{check_name} must register and defer failure to an assert")
        _, follow = next_task(i)
        self.assertIsNotNone(key_value(follow, "ansible.builtin.assert"),
                             f"{check_name} must be followed by an assert task")
        that = " ".join(follow)
        self.assertIn(f"{var}.status.ActiveState == 'active'", that)
        msg = key_value(follow, "fail_msg")
        self.assertIsNotNone(msg)
        self.assertIn(f"{unit}.service", msg)
        self.assertIn(f"journalctl -u {unit}.service", msg)
        self.assertIn(f"podman logs {unit}", msg)
        self.assert_missing_source_branch(msg, unit, var)
        return msg

    def assert_missing_source_branch(self, msg: str, unit: str, var: str):
        # The service asserts run before Probe M and the first failed assert
        # ends the host's play, so when the Quadlet source is missing (the
        # generator made no unit: LoadState not-found) the operator only ever
        # sees THIS message. It must then point at the source, not the logs.
        m = re.match(r"^\{%\s*if\s+(.+?)\s*%\}(.*)\{%\s*else\s*%\}(.*)\{%\s*endif\s*%\}$", msg)
        self.assertIsNotNone(m, f"{unit} fail_msg must branch on the unit's LoadState: {msg}")
        cond, not_found, loaded = m.group(1), m.group(2), m.group(3)
        self.assertIn(f"{var}.status.LoadState", cond)
        self.assertIn("== 'not-found'", cond)
        self.assertIn(f"/etc/containers/systemd/{unit}.container", not_found)
        self.assertIn(f"{INSTALLING_ROLE} role", not_found)
        self.assertNotIn("journalctl", not_found)
        self.assertNotIn("podman logs", not_found)
        self.assertIn(f"journalctl -u {unit}.service", loaded)
        self.assertIn(f"podman logs {unit}", loaded)
        self.assertNotIn(f"{INSTALLING_ROLE} role", loaded)

    def test_gluetun_service_failure_names_generated_service_logs(self):
        self.assert_register_then_assert("Check Gluetun service is active",
                                         "radiobox-gluetun", "gluetun_status")

    def test_chromium_service_failure_names_generated_service_logs(self):
        self.assert_register_then_assert("Check Chromium service is active",
                                         "radiobox-bbc-chromium", "chromium_status")

    def test_resolver_service_failure_names_generated_service_logs(self):
        self.assert_register_then_assert("Check resolver service is active",
                                         "radiobox-resolver", "resolver_status")


class SourceSideDiagnosticsTests(unittest.TestCase):
    def source_msg(self) -> str:
        _, lines = find_task("Assert Quadlet Image= refs are present")
        msg = key_value(lines, "fail_msg")
        self.assertIsNotNone(msg)
        return msg

    def test_source_failure_names_container_file_and_installing_role(self):
        msg = self.source_msg()
        self.assertIn("/etc/containers/systemd/{{ item.item }}.container", msg)
        self.assertIn("Image=localhost/{{ item.item }}:", msg)
        self.assertIn(f"{INSTALLING_ROLE} role", msg)
        self.assertTrue(
            (REPO_ROOT / f"deploy/ansible/roles/{INSTALLING_ROLE}/tasks/main.yml").exists())

    def test_source_failure_leads_with_the_source_not_the_service(self):
        # The Quadlet source is named first; the service-side log hints that
        # resolver-packaging / orchestrator-packaging require come after it.
        msg = self.source_msg()
        self.assertTrue(msg.startswith("Quadlet source /etc/containers/systemd/"), msg)
        self.assertLess(msg.index(f"{INSTALLING_ROLE} role"), msg.index("journalctl"))

    def test_source_and_service_messages_differ(self):
        _, follow = next_task(find_task("Check Gluetun service is active")[0])
        self.assertNotEqual(key_value(follow, "fail_msg"), self.source_msg())


class GeneratorOutputDiagnosticsTests(unittest.TestCase):
    def test_non_generated_unit_is_reported_as_not_quadlet_output(self):
        i, check = find_task("resolve to Quadlet generator output")
        self.assertEqual(key_value(check, "register"), "quadlet_generated_units")
        self.assertEqual(key_value(check, "failed_when"), "false")
        _, follow = next_task(i)
        self.assertIsNotNone(key_value(follow, "ansible.builtin.assert"))
        self.assertIn("item.rc == 0", " ".join(follow))
        self.assertEqual(key_value(follow, "loop"), "{{ quadlet_generated_units.results }}")
        msg = key_value(follow, "fail_msg")
        self.assertIsNotNone(msg)
        self.assertIn("not Quadlet generator output", msg)
        self.assertIn("/run/systemd/generator/{{ item.item }}.service", msg)
        self.assertIn("/etc/containers/systemd/{{ item.item }}.container", msg)


if __name__ == "__main__":
    unittest.main()
