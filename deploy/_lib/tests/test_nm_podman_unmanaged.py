"""Run from repo root: python3 -m unittest deploy._lib.tests.test_nm_podman_unmanaged

Guards the fix for the 2026-11-12 Pi deploy failure ("Wait for resolver health
endpoint ... [Errno 113] No route to host").

Raspberry Pi OS ships a catch-all NetworkManager profile (`netplan-eth0`,
netplan `match: {}`, so no interface name) with autoconnect on. It matches
every ethernet-type device, including the host end of a Podman container link
(`veth0`). NetworkManager normally "assumes" a new veth as externally managed,
but when it loses that race it activates `netplan-eth0` on the veth, runs DHCP,
and on each 45 s DHCP timeout detaches the veth from `podman0`. The gluetun
container (and the resolver sharing its network namespace) is then cut off
from the host and from the VPN server until the healthcheck kills it.

The fix is host configuration: NetworkManager must treat `veth*` as unmanaged.
`update.yml` never re-runs bootstrap roles, so the role has to be in both
playbooks, and ahead of service_lifecycle (which starts gluetun). The dev VM
runs systemd-networkd, not NetworkManager, so the role must skip there.

Dependency-free text assertions, matching the other deploy tests.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
ANSIBLE = REPO_ROOT / "deploy/ansible"

ROLE_TASKS = ANSIBLE / "roles/nm_podman_unmanaged/tasks/main.yml"
VERIFY_TASKS = ANSIBLE / "roles/verification/tasks/main.yml"

ROLE_LINE = "- role: nm_podman_unmanaged"
LIFECYCLE_LINE = "- role: service_lifecycle"


def _task_block(text: str, name_fragment: str) -> str:
    """Return the YAML text of the first task whose name contains the fragment."""
    tasks = re.split(r"(?m)^(?=- name: )", text)
    for task in tasks:
        first_line = task.splitlines()[0] if task else ""
        if name_fragment in first_line:
            return task
    raise AssertionError(f"no task named like {name_fragment!r}")


class RoleTests(unittest.TestCase):
    def setUp(self):
        self.assertTrue(ROLE_TASKS.is_file(), f"missing role: {ROLE_TASKS}")
        self.tasks = ROLE_TASKS.read_text()

    def test_writes_a_networkmanager_conf_d_drop_in(self):
        self.assertRegex(
            self.tasks, r"dest:\s*/etc/NetworkManager/conf\.d/\S+\.conf"
        )

    def test_drop_in_marks_veth_devices_unmanaged(self):
        # [keyfile] is the section NetworkManager reads unmanaged-devices from.
        m = re.search(
            r"\[keyfile\]\s*\n\s*unmanaged-devices=(\S+)", self.tasks
        )
        self.assertIsNotNone(m, "no [keyfile] unmanaged-devices line")
        self.assertIn("interface-name:veth*", m.group(1).split(";"))

    def test_skips_hosts_without_networkmanager(self):
        # The dev VM has no NetworkManager; writing the drop-in or calling
        # nmcli there must not happen.
        self.assertRegex(self.tasks, r"path:\s*/etc/NetworkManager\b")
        for fragment in ("unmanaged", "Reload"):
            block = _task_block(self.tasks, fragment)
            self.assertRegex(
                block,
                r"(?m)^\s+when:.*\.stat\.exists",
                f"task {fragment!r} is not gated on NetworkManager presence",
            )

    def test_reloads_networkmanager_only_when_the_drop_in_changed(self):
        block = _task_block(self.tasks, "Reload")
        self.assertIn("nmcli general reload conf", block)
        self.assertRegex(block, r"(?m)^\s+when:.*\bchanged\b")


class PlaybookWiringTests(unittest.TestCase):
    def _assert_before_lifecycle(self, playbook: str):
        text = (ANSIBLE / playbook).read_text()
        self.assertIn(ROLE_LINE, text, f"{playbook} does not run the role")
        self.assertLess(
            text.index(ROLE_LINE),
            text.index(LIFECYCLE_LINE),
            f"{playbook}: role must run before service_lifecycle starts gluetun",
        )

    def test_update_playbook_runs_role_before_service_lifecycle(self):
        # update.yml is what `make update-pi` runs; bootstrap never re-runs.
        self._assert_before_lifecycle("update.yml")

    def test_bootstrap_playbook_runs_role_before_service_lifecycle(self):
        self._assert_before_lifecycle("bootstrap.yml")


class VerifyTests(unittest.TestCase):
    def test_verify_fails_when_a_veth_is_not_unmanaged(self):
        block = _task_block(VERIFY_TASKS.read_text(), "veth")
        self.assertIn("nmcli", block)
        self.assertIn("unmanaged", block)
        # Hosts without NetworkManager pass rather than fail on a missing nmcli.
        self.assertIn("command -v nmcli", block)


if __name__ == "__main__":
    unittest.main()
