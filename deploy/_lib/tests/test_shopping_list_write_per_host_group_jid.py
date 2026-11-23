"""Run from repo root: python3 -m unittest deploy._lib.tests.test_shopping_list_write_per_host_group_jid

The Pi and the dev VM target distinct WhatsApp groups purely through their
host_vars: the orchestrator env template renders each host's own
`radiobox_shopping_list_group_jid`, and neither the env template, the
orchestrator Quadlet template nor the orchestrator code branches on the
hostname. The post-to-that-group half is
crates/radiobox-orchestrator/tests/shopping_list_write_per_host_group_jid.rs.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path

try:  # not in the repo's bare python3; present in Ansible's interpreter
    import jinja2
except ImportError:  # pragma: no cover
    jinja2 = None


REPO_ROOT = Path(__file__).resolve().parents[3]
ANSIBLE = REPO_ROOT / "deploy/ansible"
ENV_TEMPLATE = ANSIBLE / "roles/env_rendering/templates/orchestrator.env.j2"
QUADLET_TEMPLATE = ANSIBLE / "roles/quadlet_install/templates/radiobox-orchestrator.container.j2"
ORCHESTRATOR_SRC = REPO_ROOT / "crates/radiobox-orchestrator/src"
HOSTS = ("radiobox-pi", "radiobox-vm")
JID_LINE = re.compile(r"^RADIOBOX_SHOPPING_LIST_GROUP_JID=.*$", re.M)
HOSTNAME_VARS = (
    "inventory_hostname",
    "ansible_hostname",
    "ansible_fqdn",
    "ansible_nodename",
    "group_names",
)
HOSTNAME_MARKERS = (*HOSTNAME_VARS, "radiobox-pi", "radiobox-vm")


def host_var_jid(host: str) -> str:
    text = (ANSIBLE / "inventory/host_vars" / f"{host}.yml").read_text()
    m = re.search(r'^radiobox_shopping_list_group_jid:\s*"?([^"\s]+)"?\s*$', text, re.M)
    assert m, f"{host} host_vars set no radiobox_shopping_list_group_jid"
    return m.group(1)


def render_jid_line(line: str, host: str) -> str:
    """Render the env line as Ansible would for `host`. Uses jinja2 when
    the interpreter has it; otherwise substitutes the one expression form
    the template is asserted to use (bare python3 in make test-local)."""
    host_vars = {
        "radiobox_shopping_list_group_jid": host_var_jid(host),
        # Passed so a hostname branch in the line would be live.
        "inventory_hostname": host,
    }
    if jinja2 is not None:
        env = jinja2.Environment(undefined=jinja2.StrictUndefined)
        return env.from_string(line).render(**host_vars)

    def sub(m: re.Match) -> str:
        return host_vars.get(m.group(1), "")

    return re.sub(r"\{\{\s*(\w+)\s*\|\s*default\(''\)\s*\}\}", sub, line)


class PerHostShoppingListGroupTests(unittest.TestCase):
    # spec: shopping-list-write/pi-and-utm-target-distinct-groups-via-host-specific-config
    def test_host_vars_name_distinct_groups(self):
        jids = {h: host_var_jid(h) for h in HOSTS}
        for jid in jids.values():
            self.assertTrue(jid.endswith("@g.us"), jid)
        self.assertNotEqual(jids["radiobox-pi"], jids["radiobox-vm"])

    # spec: shopping-list-write/pi-and-utm-target-distinct-groups-via-host-specific-config
    def test_env_template_renders_each_hosts_own_jid(self):
        line = JID_LINE.search(ENV_TEMPLATE.read_text()).group(0)
        rendered = {}
        for host in HOSTS:
            rendered[host] = render_jid_line(line, host)
            self.assertEqual(
                rendered[host],
                f"RADIOBOX_SHOPPING_LIST_GROUP_JID={host_var_jid(host)}",
            )
        self.assertNotEqual(rendered["radiobox-pi"], rendered["radiobox-vm"])

    # spec: shopping-list-write/pi-and-utm-target-distinct-groups-via-host-specific-config
    def test_env_template_jid_line_is_a_plain_host_var_substitution(self):
        text = ENV_TEMPLATE.read_text()
        self.assertEqual(len(JID_LINE.findall(text)), 1)
        self.assertEqual(
            JID_LINE.search(text).group(0),
            "RADIOBOX_SHOPPING_LIST_GROUP_JID={{ radiobox_shopping_list_group_jid | default('') }}",
        )

    # spec: shopping-list-write/pi-and-utm-target-distinct-groups-via-host-specific-config
    def test_no_hostname_conditional_in_templates(self):
        for path in (ENV_TEMPLATE, QUADLET_TEMPLATE):
            text = path.read_text()
            tags = re.findall(r"\{%-?\s*(?:if|elif)\b(.*?)-?%\}", text, re.S)
            for marker in HOSTNAME_MARKERS:
                with self.subTest(path=str(path.relative_to(REPO_ROOT)), marker=marker):
                    if marker in HOSTNAME_VARS:
                        self.assertNotIn(marker, text)
                    for tag in tags:
                        self.assertNotIn(marker, tag)

    # spec: shopping-list-write/pi-and-utm-target-distinct-groups-via-host-specific-config
    def test_no_hostname_branch_in_orchestrator_jid_code(self):
        # Every production file that touches the group JID.
        sources = [
            p
            for p in sorted(ORCHESTRATOR_SRC.rglob("*.rs"))
            if "shopping_list_group_jid" in p.read_text()
            and p.name != "test_default.rs"
            and not p.name.endswith("_tests.rs")
        ]
        self.assertIn(ORCHESTRATOR_SRC / "config.rs", sources)
        self.assertIn(ORCHESTRATOR_SRC / "http/shopping.rs", sources)
        for path in sources:
            text = path.read_text().lower()
            for marker in (*HOSTNAME_MARKERS, "hostname"):
                with self.subTest(path=str(path.relative_to(REPO_ROOT)), marker=marker):
                    self.assertNotIn(marker, text)


if __name__ == "__main__":
    unittest.main()
