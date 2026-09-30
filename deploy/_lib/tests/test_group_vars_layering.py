"""Run from repo root: python3 -m unittest deploy._lib.tests.test_group_vars_layering

group_vars layering (.scratch/archive/architecture-debt-survey/11-deploy-duplication.md §3):
values shared by the Pi and the laptop VMs live once in all.yml; connection
variables never do, because group_vars/all also reaches Ansible's implicit
`localhost`, and a `delegate_to: localhost` + `become: false` task takes its
become setting from the delegated host's vars (a connection var beats the task
keyword) — so `ansible_become` in all.yml would sudo on the control laptop.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
GROUP_VARS = REPO_ROOT / "deploy/ansible/inventory/group_vars"

SHARED_KEYS = (
    "radiobox_on_demand_ranking",
    "bbc_bridge_packages",
    "resolver_port",
    "resolver_host",
    "bbc_cdp_port",
    "resolver_storage_state_path",
    "resolver_url_for_orchestrator",
    "gluetun_firewall",
    "gluetun_openvpn_config_filename",
    "radiobox_asr_fallback",
    "radiobox_lights_zones",
)


def top_level_keys(name: str) -> list[str]:
    text = (GROUP_VARS / name).read_text()
    return re.findall(r"(?m)^([A-Za-z_][A-Za-z0-9_]*):", text)


class GroupVarsLayeringTests(unittest.TestCase):
    def test_connection_become_vars_never_live_in_all_yml(self):
        keys = top_level_keys("all.yml")
        self.assertNotIn("ansible_become", keys)
        self.assertNotIn("ansible_become_method", keys)

    def test_pi_and_laptop_vms_keep_their_own_become(self):
        for name in ("pi.yml", "laptop_vms.yml"):
            text = (GROUP_VARS / name).read_text()
            self.assertRegex(text, r"(?m)^ansible_become: true$", name)
            self.assertRegex(text, r"(?m)^ansible_become_method: sudo$", name)

    def test_shared_keys_are_defined_once_in_all_yml(self):
        all_keys = top_level_keys("all.yml")
        for key in SHARED_KEYS:
            self.assertEqual(all_keys.count(key), 1, key)
            for name in ("pi.yml", "laptop_vms.yml"):
                self.assertNotIn(key, top_level_keys(name), f"{key} in {name}")

    def test_no_top_level_key_is_duplicated_within_a_file(self):
        for path in sorted(GROUP_VARS.glob("*.yml")):
            if path.name.endswith(".sops.yml"):
                continue
            keys = top_level_keys(path.name)
            dupes = sorted({k for k in keys if keys.count(k) > 1})
            self.assertEqual(dupes, [], path.name)

    def test_common_base_packages_live_in_all_yml_and_pi_keeps_dfu_util(self):
        self.assertIn("base_packages", top_level_keys("all.yml"))
        self.assertNotIn("base_packages", top_level_keys("laptop_vms.yml"))
        self.assertIn("dfu-util", (GROUP_VARS / "pi.yml").read_text())
        self.assertNotIn("dfu-util", (GROUP_VARS / "all.yml").read_text())


if __name__ == "__main__":
    unittest.main()
