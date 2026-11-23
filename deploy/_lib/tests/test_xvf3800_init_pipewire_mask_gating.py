"""Run from repo root: python3 -m unittest deploy._lib.tests.test_xvf3800_init_pipewire_mask_gating

Guards the host-session PipeWire masking in the xvf3800_init role
(pi-deployment: "Hosts without the XVF are unaffected" and "Re-running the
deploy is a no-op for the masking").

Dependency-free text assertions over the role's tasks file, matching the other
deploy tests: the tasks are split into blocks on their `- name:` lines and each
masking-related block's module, arguments and `when:` gate are checked.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
ROLE = REPO_ROOT / "deploy/ansible/roles/xvf3800_init"
TASKS = ROLE / "tasks/main.yml"
DEFAULTS = ROLE / "defaults/main.yml"
PI_GROUP_VARS = REPO_ROOT / "deploy/ansible/inventory/group_vars/pi.yml"

MASK_DIR = "/home/{{ xvf3800_init_service_user }}/.config/systemd/user"


def task_blocks(text: str) -> dict[str, str]:
    """Map each top-level task name to its block text."""
    blocks: dict[str, str] = {}
    code = "\n".join(l for l in text.splitlines() if not l.lstrip().startswith("#"))
    parts = re.split(r"(?m)^- name: ", code)
    for part in parts[1:]:
        name, _, _body = part.partition("\n")
        blocks[name.strip()] = part
    return blocks


def when_conditions(block: str) -> list[str]:
    """The `when:` conditions of a task block (inline or list form)."""
    m = re.search(r"(?m)^  when:(.*)$", block)
    if not m:
        return []
    inline = m.group(1).strip()
    if inline:
        return [inline]
    rest = block[m.end():].splitlines()[1:]
    conds = []
    for line in rest:
        item = re.match(r"^    - (.*)$", line)
        if not item:
            break
        conds.append(item.group(1).strip())
    return conds


def masked_units(text: str) -> list[str]:
    """Items of the top-level `xvf3800_init_masked_pipewire_units:` list."""
    m = re.search(r"(?m)^xvf3800_init_masked_pipewire_units:\s*\n((?:  - .*\n?)+)", text)
    if not m:
        return []
    return [line[4:].strip() for line in m.group(1).splitlines()]


class MaskingTasksMixin:
    def setUp(self):
        self.text = TASKS.read_text()
        self.blocks = task_blocks(self.text)
        self.masking = {
            name: body
            for name, body in self.blocks.items()
            if "PipeWire" in name or "service-user UID" in name
        }

    def mask_task(self) -> str:
        names = [n for n in self.blocks if n.startswith("Mask the host-session PipeWire")]
        self.assertEqual(len(names), 1, names)
        return self.blocks[names[0]]


class HostsWithoutXvfUnaffectedTests(MaskingTasksMixin, unittest.TestCase):
    # spec: pi-deployment/hosts-without-the-xvf-are-unaffected
    def test_masking_tasks_short_circuit_on_the_xvf_absent_fact(self):
        # The fact is derived from lsusb finding the device (and the role
        # being enabled) — not from the host name — so a host with no XVF3800
        # (the dev VM) gets _xvf3800_present == false.
        fact = self.blocks["Record XVF3800 presence as a fact"]
        self.assertIn(
            '_xvf3800_present: "{{ xvf3800_init_enabled and _xvf3800_lsusb.rc == 0 }}"',
            fact,
        )
        detect = self.blocks["Detect XVF3800 USB device presence"]
        self.assertIn("lsusb -d {{ xvf3800_init_usb_vid_pid }}", detect)
        self.assertIn("failed_when: false", detect)

        # Every masking-related task (dir, mask, uid, live stop) is gated on it.
        self.assertGreaterEqual(len(self.masking), 4, list(self.masking))
        for name, body in self.masking.items():
            self.assertIn("_xvf3800_present", when_conditions(body), name)

    # spec: pi-deployment/hosts-without-the-xvf-are-unaffected
    def test_no_pipewire_unit_is_masked_outside_the_gate(self):
        # No other task in the role writes into the user-unit dir or links to
        # /dev/null, so with the gate false no unit is masked on that host.
        for name, body in self.blocks.items():
            if name in self.masking:
                continue
            self.assertNotIn(".config/systemd/user", body, name)
            self.assertNotIn("/dev/null", body, name)
            self.assertNotIn("mask", body.lower().replace("masked", ""), name)


class RerunIsNoOpForMaskingTests(MaskingTasksMixin, unittest.TestCase):
    # spec: pi-deployment/re-running-the-deploy-is-a-no-op-for-the-masking
    def test_mask_is_an_idempotent_symlink_to_dev_null(self):
        mask = self.mask_task()
        self.assertIn("ansible.builtin.file:", mask)
        self.assertIn("src: /dev/null", mask)
        self.assertIn(f'dest: "{MASK_DIR}/{{{{ item }}}}"', mask)
        self.assertIn("state: link", mask)
        self.assertIn("loop: \"{{ xvf3800_init_masked_pipewire_units }}\"", mask)
        self.assertIn("register: _xvf3800_pw_mask", mask)
        # No forced change reporting: the file module reports ok when the
        # symlink already points at /dev/null.
        self.assertNotIn("changed_when", mask)

    # spec: pi-deployment/re-running-the-deploy-is-a-no-op-for-the-masking
    def test_follow_up_tasks_only_run_when_a_mask_changed(self):
        for name, body in self.masking.items():
            if name.startswith(("Resolve the service-user UID", "Stop any live")):
                self.assertIn("_xvf3800_pw_mask is changed", when_conditions(body), name)
                self.assertIn("changed_when: false", body, name)
        dir_task = self.blocks[
            "Ensure the service-user systemd --user unit dir exists (for PipeWire masks)"
        ]
        self.assertIn("state: directory", dir_task)
        self.assertNotIn("changed_when", dir_task)

    # spec: pi-deployment/re-running-the-deploy-is-a-no-op-for-the-masking
    def test_host_session_pipewire_stays_masked_on_rerun(self):
        # Nothing in the role removes or unmasks the links, and the masked set
        # covers the sockets so socket activation cannot revive the daemon.
        self.assertNotIn("state: absent", self.text)
        self.assertNotIn("unmask", self.text)
        required = {
            "pipewire.service",
            "pipewire-pulse.service",
            "wireplumber.service",
            "pipewire.socket",
            "pipewire-pulse.socket",
        }
        # The Pi resolves the list from group_vars (which beats the role
        # default); check both, and that they agree.
        pi_units = masked_units(PI_GROUP_VARS.read_text())
        default_units = masked_units(DEFAULTS.read_text())
        self.assertTrue(required <= set(pi_units), pi_units)
        self.assertTrue(required <= set(default_units), default_units)
        self.assertEqual(sorted(pi_units), sorted(default_units))


if __name__ == "__main__":
    unittest.main()
