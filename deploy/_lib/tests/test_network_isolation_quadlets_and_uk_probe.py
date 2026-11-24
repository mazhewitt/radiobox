"""Run from repo root: python3 -m unittest deploy._lib.tests.test_network_isolation_quadlets_and_uk_probe

Offline guards for the network-isolation capability: the gluetun / chromium /
resolver Quadlet sources, their netns semantics and LAN exposure, and verify.sh
Probe A (BBC UK eligibility).

Textual for the Quadlets and Ansible tasks (nothing offline runs a playbook, see
deploy/TESTING.md). Probe A is executed: its function and inline block are cut
out of verify.sh and run under bash with `run_remote_root` stubbed, so the test
sees the real failure messages and the real non-zero exit.
"""

from __future__ import annotations

import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
TEMPLATES = REPO_ROOT / "deploy/ansible/roles/quadlet_install/templates"
QUADLET_TASKS = REPO_ROOT / "deploy/ansible/roles/quadlet_install/tasks/main.yml"
VERIFY_ROLE = REPO_ROOT / "deploy/ansible/roles/verification/tasks/main.yml"
GROUP_VARS = REPO_ROOT / "deploy/ansible/inventory/group_vars/all.yml"
VERIFY_SH = REPO_ROOT / "deploy/satellite/verify.sh"

BBC_UNITS = ("radiobox-gluetun", "radiobox-bbc-chromium", "radiobox-resolver")


def sections(path: Path) -> dict[str, list[str]]:
    """{section: [directive lines]} with comments, blanks and jinja comments dropped."""
    text = re.sub(r"\{#.*?#\}", "", path.read_text(), flags=re.S)
    out: dict[str, list[str]] = {}
    current = None
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        m = re.fullmatch(r"\[(\w+)\]", line)
        if m:
            current = m.group(1)
            out.setdefault(current, [])
        elif current is not None:
            out[current].append(line)
    return out


def tasks(path: Path) -> list[tuple[str, str]]:
    """[(task name, body)] in file order, split on top-level `- name:`."""
    parts = re.split(r"(?m)^- name: ", path.read_text())[1:]
    result = []
    for part in parts:
        name, _, body = part.partition("\n")
        result.append((name.strip().strip('"'), body))
    return result


class QuadletSourcesTests(unittest.TestCase):
    # spec: network-isolation/quadlet-sources-exist-for-all-three-services
    def test_quadlet_sources_installed_for_gluetun_chromium_resolver_and_checked_as_generator_output(self):
        dest = re.search(r'(?m)^quadlet_dest_dir:\s*"([^"]+)"', GROUP_VARS.read_text())
        self.assertIsNotNone(dest)
        self.assertEqual(dest.group(1), "/etc/containers/systemd")

        install = tasks(QUADLET_TASKS)
        for unit in BBC_UNITS:
            with self.subTest(unit=unit):
                self.assertTrue((TEMPLATES / f"{unit}.container.j2").is_file())
                matching = [
                    body for _, body in install
                    if "ansible.builtin.template:" in body
                    and f"src: {unit}.container.j2" in body
                    and f'dest: "{{{{ quadlet_dest_dir }}}}/{unit}.container"' in body
                ]
                self.assertEqual(len(matching), 1, f"{unit} must be installed once into quadlet_dest_dir")
                self.assertIn(f"Image=localhost/{unit}:", (TEMPLATES / f"{unit}.container.j2").read_text())

        # `systemctl cat` for each service must resolve to Quadlet generator output.
        guarded = re.search(r"(?ms)^radiobox_guarded_units:.*?^\s*\}\}", GROUP_VARS.read_text()).group(0)
        for unit in BBC_UNITS:
            self.assertIn(f"'{unit}'", guarded)
        generator = [
            body for name, body in tasks(VERIFY_ROLE)
            if name.startswith("Check ") and "Quadlet generator output" in name
        ]
        self.assertEqual(len(generator), 1)
        self.assertIn("systemctl cat '{{ item }}.service'", generator[0])
        self.assertIn("/run/systemd/generator/{{ item }}.service", generator[0])
        self.assertIn('loop: "{{ radiobox_guarded_units }}"', generator[0])
        # The check registers; the paired assert fails the play per unit.
        self.assertIn("register: quadlet_generated_units", generator[0])
        asserts = [
            body for name, body in tasks(VERIFY_ROLE)
            if name == "Assert every guarded unit is Quadlet generator output"
        ]
        self.assertEqual(len(asserts), 1)
        self.assertIn("item.rc == 0", asserts[0])
        self.assertIn('loop: "{{ quadlet_generated_units.results }}"', asserts[0])


class BehaviouralSemanticsTests(unittest.TestCase):
    # spec: network-isolation/behavioural-semantics-remain-unchanged-after-migration
    def test_gluetun_keeps_net_admin_tun_and_env_file_and_dependents_join_its_netns_bound_to_it(self):
        gluetun = sections(TEMPLATES / "radiobox-gluetun.container.j2")["Container"]
        self.assertIn("AddCapability=NET_ADMIN", gluetun)
        self.assertIn("AddDevice=/dev/net/tun", gluetun)
        self.assertIn("EnvironmentFile=/etc/radiobox/gluetun.env", gluetun)
        self.assertIn("ContainerName=radiobox-gluetun", gluetun)

        for unit in ("radiobox-bbc-chromium", "radiobox-resolver"):
            with self.subTest(unit=unit):
                parsed = sections(TEMPLATES / f"{unit}.container.j2")
                self.assertIn("Network=container:radiobox-gluetun", parsed["Container"])
                unit_lines = parsed["Unit"]
                self.assertIn("BindsTo=radiobox-gluetun.service", unit_lines)
                self.assertIn("PartOf=radiobox-gluetun.service", unit_lines)
                after = [l for l in unit_lines if l.startswith("After=")]
                self.assertTrue(
                    any(re.match(r"After=([^{]*\s)?radiobox-gluetun\.service(\s|\{|$)", l) for l in after),
                    f"{unit} must order After=radiobox-gluetun.service: {after}",
                )


class ResolverLanExposureTests(unittest.TestCase):
    # spec: network-isolation/resolver-loses-lan-ip-exposure-when-running-in-bbc
    def test_resolver_port_is_published_on_loopback_only_via_gluetun_and_orchestrator_uses_host_network(self):
        gluetun = sections(TEMPLATES / "radiobox-gluetun.container.j2")["Container"]
        publishes = [l for l in gluetun if l.startswith("PublishPort=")]
        port_3000 = [l for l in publishes if l.endswith(":3000")]
        self.assertEqual(port_3000, ["PublishPort=127.0.0.1:3000:3000"])
        for line in publishes:
            self.assertTrue(line.startswith("PublishPort=127.0.0.1:"), line)

        resolver = sections(TEMPLATES / "radiobox-resolver.container.j2")["Container"]
        self.assertFalse([l for l in resolver if l.startswith("PublishPort=")])
        self.assertIn("Network=container:radiobox-gluetun", resolver)

        orchestrator = sections(TEMPLATES / "radiobox-orchestrator.container.j2")["Container"]
        self.assertIn("Network=host", orchestrator)


def _probe_a_harness() -> str:
    text = VERIFY_SH.read_text()
    fetch = re.search(r"(?ms)^fetch_bbc_uk_eligibility\(\) \{.*?^\}\n", text).group(0)
    pass_fail = re.search(r"(?ms)^probe_pass\(\) \{.*?^probe_fail\(\) \{.*?^\}\n", text).group(0)
    block = re.search(
        r'(?ms)^if \[\[ "\$namespace_present" == true \]\]; then\n  if bbc_probe=.*?^fi\n', text
    ).group(0)
    # The script's final verdict is the LAST failures>0 check (an earlier one only notes).
    final = re.findall(r"(?ms)^if \(\( failures > 0 \)\); then\n.*?^fi\n", text)[-1]
    remote = (REPO_ROOT / "deploy/lib/remote.sh").read_text()
    die = re.search(r"(?ms)^die\(\) \{.*?^\}\n", remote).group(0)
    return (
        "set -euo pipefail\nfailures=0\nnamespace_present=true\n"
        'run_remote_root() { if [[ -n "${USERINFO_BODY:-}" ]]; then printf "%s" "$USERINFO_BODY"; else return 22; fi; }\n'
        + die + pass_fail + fetch + block + final + 'echo "ALL-PASSED"\n'
    )


class ProbeAUkEligibilityTests(unittest.TestCase):
    def _run(self, body: str | None) -> subprocess.CompletedProcess:
        env = dict(os.environ)
        env.pop("USERINFO_BODY", None)
        if body is not None:
            env["USERINFO_BODY"] = body
        with tempfile.NamedTemporaryFile("w", suffix=".sh", delete=False) as fh:
            fh.write(_probe_a_harness())
            script = fh.name
        try:
            return subprocess.run(
                ["bash", script], capture_output=True, text=True, env=env, timeout=60
            )
        finally:
            os.unlink(script)

    # spec: network-isolation/a-vpn-exit-bbc-has-flagged-fails-the-probe
    def test_flagged_exit_or_unreachable_userinfo_fails_probe_a_naming_values_and_exits_non_zero(self):
        ok = self._run('{"X-Ip_is_uk_combined": "yes", "X-Country": "gb"}')
        self.assertEqual(ok.returncode, 0, ok.stderr)
        self.assertIn("PASS Probe A:", ok.stdout)

        flagged = self._run('{"X-Ip_is_uk_combined": "no", "X-Country": "nl"}')
        self.assertNotEqual(flagged.returncode, 0)
        self.assertIn("FAIL Probe A:", flagged.stdout)
        self.assertIn("X-Ip_is_uk_combined=no", flagged.stdout)
        self.assertIn("X-Country=nl", flagged.stdout)
        self.assertNotIn("ALL-PASSED", flagged.stdout)
        self.assertIn("verification probe(s) failed", flagged.stderr)

        unreachable = self._run(None)
        self.assertNotEqual(unreachable.returncode, 0)
        self.assertIn("FAIL Probe A: bbc.co.uk/userinfo unreachable", unreachable.stdout)
        self.assertNotIn("ALL-PASSED", unreachable.stdout)


if __name__ == "__main__":
    unittest.main()
