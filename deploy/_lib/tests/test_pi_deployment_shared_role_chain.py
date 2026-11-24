"""Run from repo root: python3 -m unittest deploy._lib.tests.test_pi_deployment_shared_role_chain

pi-deployment: the Pi reuses the dev VM's Ansible roles unchanged. The
bootstrap playbook is one play whose host group comes from `target`
(`laptop_vms` by default, `pi` from `make deploy-pi`), so both targets run
the same role chain. No shared role branches on host name or host group
(the only group gates are two dev-VM-only mDNS lookups that are inert on the
Pi), and the
PipeWire container rides the shared `quadlet_install` / `image_delivery`
paths gated only by `pipewire_enabled`.

Dependency-free text assertions, matching the other deploy tests.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
ANSIBLE = REPO_ROOT / "deploy/ansible"
BOOTSTRAP = ANSIBLE / "bootstrap.yml"
MAKEFILE = REPO_ROOT / "Makefile"

CHAIN = [
    "base_packages",
    "podman_systemd",
    "nm_podman_unmanaged",
    "gluetun_netns",
    "image_delivery",
    "env_rendering",
    "quadlet_install",
    "service_lifecycle",
]

PIPEWIRE_GATE = "pipewire_enabled | default(false) | bool"

# Anything that tells one host from another by name or group.
HOST_IDENTITY = re.compile(
    r"inventory_hostname|group_names|(?<![\w-])groups\s*\[|hostvars\s*\["
    r"|ansible_hostname|ansible_fqdn|ansible_nodename"
)
DEV_VM_GROUP_GATE = "- \"'laptop_vms' in group_names\""


def _tasks(path: Path) -> list[str]:
    """Split an Ansible task file into top-level `- name:` blocks."""
    text = path.read_text()
    return [b for b in re.split(r"(?m)^(?=- name:)", text) if b.startswith("- name:")]


class PiReusesUnchangedAnsibleRoles(unittest.TestCase):
    # spec: pi-deployment/pi-reuses-unchanged-ansible-roles
    def test_pi_bootstrap_runs_the_dev_vm_role_chain_with_no_pi_branches(self) -> None:
        text = BOOTSTRAP.read_text()

        # One play, its host group picked by `target`: dev VM by default,
        # the Pi when `make deploy-pi` passes target=pi.
        self.assertEqual(text.count("hosts:"), 1, "bootstrap.yml must be a single play")
        self.assertIn("hosts: \"{{ target | default('laptop_vms') }}\"", text)
        self.assertRegex(
            MAKEFILE.read_text(),
            r"ansible-playbook bootstrap\.yml -e target=pi --limit pi",
        )
        roles = re.findall(r"(?m)^\s*- role: (\S+)\s*$", text)
        self.assertEqual(roles, CHAIN)
        self.assertNotRegex(text.split("roles:", 1)[1].split("post_tasks:", 1)[0], r"(?m)^\s+when:")

        # nm_podman_unmanaged self-skips without NetworkManager.
        for block in _tasks(ANSIBLE / "roles/nm_podman_unmanaged/tasks/main.yml"):
            if "Detect NetworkManager" in block:
                self.assertIn("/etc/NetworkManager", block)
                continue
            self.assertIn("when: _nm_config_dir.stat.exists", block, block)

        # No role in the chain branches on host identity: not on the
        # hostname, not on host-group membership. The only host-identity
        # tokens allowed are `{{ inventory_hostname }}` interpolated into a
        # message, and the two dev-VM-only mDNS gates checked below.
        seen_dev_vm_gates: list[str] = []
        for role in CHAIN:
            for f in (ANSIBLE / "roles" / role).rglob("*"):
                if not f.is_file() or f.suffix not in {".yml", ".yaml", ".j2"}:
                    continue
                body = f.read_text()
                self.assertNotRegex(body, r"radiobox-pi\b", str(f))
                for line in body.splitlines():
                    if not HOST_IDENTITY.search(line):
                        continue
                    stripped = line.strip()
                    if stripped == DEV_VM_GROUP_GATE:
                        seen_dev_vm_gates.append(f"{f.relative_to(ANSIBLE)}")
                        continue
                    without_messages = line.replace("{{ inventory_hostname }}", "")
                    self.assertNotRegex(without_messages, HOST_IDENTITY, f"{f}: {line}")

        # The dev-VM-only gates sit on the two mDNS lookups, each also gated
        # on a `.local` endpoint, and the Pi's endpoints are plain IPs, so the
        # Pi would skip those tasks with or without the group gate.
        self.assertEqual(seen_dev_vm_gates, ["roles/env_rendering/tasks/main.yml"] * 2)
        gated = [
            b for b in _tasks(ANSIBLE / "roles/env_rendering/tasks/main.yml")
            if DEV_VM_GROUP_GATE in b
        ]
        self.assertEqual(len(gated), 2)
        for block in gated:
            self.assertRegex(block, r"^- name: Resolve laptop mDNS host for the \w+ endpoint \(dev VM only\)")
            self.assertIn("is search('\\\\.local$')", block, block)
        pi_vars = (
            (ANSIBLE / "inventory/group_vars/pi.yml").read_text()
            + (ANSIBLE / "inventory/host_vars/radiobox-pi.yml").read_text()
        )
        for var in ("ollama_base_url", "radiobox_asr_url"):
            urls = re.findall(rf"(?m)^{var}: \"([^\"]+)\"", pi_vars)
            self.assertTrue(urls, var)
            for url in urls:
                self.assertRegex(url, r"^http://\d+\.\d+\.\d+\.\d+:\d+$", var)

    # spec: pi-deployment/pi-reuses-unchanged-ansible-roles
    def test_pipewire_ships_through_shared_roles_gated_only_by_pipewire_enabled(self) -> None:
        # Same rev map as every other per-service image.
        delivery = (ANSIBLE / "roles/image_delivery/tasks/main.yml").read_text()
        self.assertIn("pipewire_source_rev:", delivery)
        self.assertIn("_service_rev_map['pipewire']", delivery)
        self.assertRegex(delivery, r"- \{ key: pipewire,\s+value: \{ rev: \"\{\{ pipewire_source_rev \}\}\" \} \}")

        pipewire_delivery = [
            b for b in _tasks(ANSIBLE / "roles/image_delivery/tasks/main.yml")
            if re.search(r"radiobox-pipewire[-:]", b)
        ]
        self.assertTrue(pipewire_delivery)
        for block in pipewire_delivery:
            self.assertIn(f"when: {PIPEWIRE_GATE}", block, block)

        install = [
            b for b in _tasks(ANSIBLE / "roles/quadlet_install/tasks/main.yml")
            if "radiobox-pipewire.container" in b
        ]
        self.assertTrue(any(f"when: {PIPEWIRE_GATE}" in b for b in install), install)
        for block in install:
            gates = re.findall(r"(?m)^  when: (.+)$", block)
            self.assertEqual(len(gates), 1, block)
            self.assertIn(gates[0], {PIPEWIRE_GATE, f"not ({PIPEWIRE_GATE})"}, block)


if __name__ == "__main__":
    unittest.main()
