"""Run from repo root: python3 -m unittest deploy._lib.tests.test_browser_control_chromium_quadlet_sole_unit_source

browser-control: the Quadlet `.container` file is the only unit source for
Chromium. The Ansible deployment installs no hand-written
`/etc/systemd/system/radiobox-bbc-chromium.service`, and the one-time slice-4
removal of such a unit is no longer performed or verified by any deployment
file. Dependency-free textual checks, per deploy/TESTING.md.
"""

from __future__ import annotations

import re
import unittest

from deploy._lib.tests.test_gluetun_restart_backoff import REPO_ROOT

DEPLOY = REPO_ROOT / "deploy"
ANSIBLE = DEPLOY / "ansible"
QUADLET_TASKS = ANSIBLE / "roles/quadlet_install/tasks/main.yml"
GROUP_VARS = ANSIBLE / "inventory/group_vars/all.yml"
LEGACY_UNIT = "/etc/systemd/system/radiobox-bbc-chromium.service"


def deployment_files() -> list:
    """Every deployment file (playbooks, roles, templates, scripts), not tests."""
    files = []
    for path in DEPLOY.rglob("*"):
        if not path.is_file() or "_lib" in path.parts or "__pycache__" in path.parts:
            continue
        if path.suffix in {".yml", ".yaml", ".j2", ".sh", ".py", ".service", ".container", ".cfg"} or path.name == "Makefile":
            files.append(path)
    return files


class ChromiumQuadletSoleUnitSourceTest(unittest.TestCase):
    # spec: browser-control/hand-written-legacy-radiobox-bbc-chromium-service-is-removed
    def test_ansible_installs_only_the_chromium_quadlet_and_no_legacy_unit_step(self) -> None:
        files = deployment_files()
        self.assertTrue(any(p.is_relative_to(ANSIBLE) for p in files))

        # THEN no hand-written radiobox-bbc-chromium.service is installed,
        # AND nothing removes or checks one any more: the legacy path is
        # named by no deployment file.
        for path in files:
            self.assertNotIn(LEGACY_UNIT, path.read_text(errors="replace"), str(path))
        templates = [p.name for p in ANSIBLE.rglob("radiobox-bbc-chromium*")]
        self.assertEqual(templates, ["radiobox-bbc-chromium.container.j2"])

        # AND the only Chromium unit Ansible installs is the Quadlet file.
        dests = []
        for path in ANSIBLE.rglob("*.yml"):
            for m in re.finditer(r"^\s*dest:\s*\"?([^\"\n]*)\"?", path.read_text(), re.M):
                if "bbc-chromium" in m.group(1) and not m.group(1).endswith(".tar"):
                    dests.append(m.group(1))
        self.assertEqual(dests, ["{{ quadlet_dest_dir }}/radiobox-bbc-chromium.container"])
        self.assertIn("src: radiobox-bbc-chromium.container.j2", QUADLET_TASKS.read_text())
        self.assertRegex(
            GROUP_VARS.read_text(),
            r'(?m)^quadlet_dest_dir:\s*"/etc/containers/systemd"\s*$')


if __name__ == "__main__":
    unittest.main()
