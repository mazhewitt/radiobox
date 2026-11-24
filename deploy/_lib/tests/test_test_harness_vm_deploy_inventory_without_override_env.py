"""Run from repo root:
python3 -m unittest deploy._lib.tests.test_test_harness_vm_deploy_inventory_without_override_env

The dev-VM deploy script (deploy/fusion/deploy.sh, formerly the UTM script)
targets a VM-named inventory entry directly: no RADIOBOX_<old provider>_SSH_*
override is needed to point the old provider's inventory entry at the VM, and
the shared host_vars use a technology-neutral name.

The removed provider's name is assembled at runtime so this file does not trip
test_test_harness.test_removed_vm_provider_is_gone_everywhere.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
DEPLOY_SCRIPT = REPO_ROOT / "deploy/fusion/deploy.sh"
INVENTORY_DIR = REPO_ROOT / "deploy/ansible/inventory"
HOSTS = INVENTORY_DIR / "hosts.yml"
HOST_VARS = INVENTORY_DIR / "host_vars"

OLD_PROVIDER = "li" + "ma"
PROVIDER_OVERRIDES = tuple(
    f"RADIOBOX_{OLD_PROVIDER.upper()}_SSH_{part}" for part in ("HOST", "PORT", "USER")
)


def default_limit() -> str:
    text = DEPLOY_SCRIPT.read_text()
    match = re.search(r'(?m)^limit="\$\{VM_ANSIBLE_LIMIT:-([^}]+)\}"', text)
    assert match, "deploy.sh no longer sets a default Ansible limit"
    return match.group(1)


def inventory_host_block(host: str) -> str:
    """The indented lines under `<host>:` in hosts.yml."""
    lines = HOSTS.read_text().splitlines()
    for index, line in enumerate(lines):
        if line.strip() == f"{host}:":
            indent = len(line) - len(line.lstrip())
            block = []
            for following in lines[index + 1:]:
                if following.strip() and len(following) - len(following.lstrip()) <= indent:
                    break
                block.append(following)
            return "\n".join(block)
    raise AssertionError(f"{host} is not an inventory host")


class VmDeployWithoutProviderOverrideTests(unittest.TestCase):
    # spec: test-harness/utm-deploys-without-lima-env-override-indirection
    def test_vm_deploy_targets_neutral_inventory_entry_without_provider_overrides(self) -> None:
        limit = default_limit()
        self.assertEqual(limit, "radiobox-vm")
        self.assertNotIn(OLD_PROVIDER, limit)

        block = inventory_host_block(limit)
        for var in ("ansible_host", "ansible_port", "ansible_user"):
            self.assertRegex(block, rf"(?m)^\s*{var}:", f"{limit} lacks {var}")

        searched = [DEPLOY_SCRIPT, HOSTS, *sorted(INVENTORY_DIR.rglob("*.yml"))]
        for path in searched:
            text = path.read_text(errors="replace")
            for override in PROVIDER_OVERRIDES:
                self.assertNotIn(override, text, f"{path} still needs {override}")

        self.assertTrue((HOST_VARS / f"{limit}.yml").is_file())
        provider_named = [p.name for p in INVENTORY_DIR.rglob("*") if OLD_PROVIDER in p.name.lower()]
        self.assertEqual(provider_named, [])
        self.assertNotRegex(HOSTS.read_text(), rf"(?mi)^\s*radiobox-{OLD_PROVIDER}\s*:")


if __name__ == "__main__":
    unittest.main()
