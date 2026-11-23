"""Run from repo root: python3 -m unittest deploy._lib.tests.test_network_isolation_verify_role_gates

Offline guards for the network-isolation checks in the verification role: the
Gluetun kill-switch state check and the bbc netns check that must fail before
the verify.sh behaviour probes run.

Nothing offline runs a playbook (deploy/TESTING.md). Task bodies are cut out of
deploy/ansible/roles/verification/tasks/main.yml as text; the shell bodies are
executed under bash with the Jinja variables substituted and host tools stubbed
as exported bash functions, so the test sees the real exit status.
"""

from __future__ import annotations

import re
import subprocess
import tempfile
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
VERIFY_ROLE = REPO_ROOT / "deploy/ansible/roles/verification/tasks/main.yml"


def role_tasks() -> list[tuple[str, str]]:
    """[(task name, task body text)] in file order, split on top-level `- name:`."""
    text = VERIFY_ROLE.read_text()
    parts = re.split(r"(?m)^- name: ", text)[1:]
    out = []
    for part in parts:
        first, _, body = part.partition("\n")
        out.append((first.strip().strip('"'), body))
    return out


def find_task(fragment: str) -> tuple[int, str, str]:
    for i, (name, body) in enumerate(role_tasks()):
        if fragment in name:
            return i, name, body
    raise AssertionError(f"no verification task named like {fragment!r}")


def block_script(body: str) -> str:
    """The `ansible.builtin.shell: |` block of a task, dedented, raw tags dropped."""
    m = re.search(r"ansible\.builtin\.shell: \|\n((?:    .*\n|\s*\n)+)", body)
    assert m, "task has no shell block"
    lines = [ln[4:] for ln in m.group(1).splitlines()]
    script = "\n".join(lines)
    return script.replace("{% raw %}", "").replace("{% endraw %}", "")


def run_bash(script: str, prelude: str = "") -> subprocess.CompletedProcess:
    return subprocess.run(
        ["bash", "-c", prelude + "\n" + script],
        capture_output=True, text=True, timeout=60,
    )


class KillSwitchCheckTests(unittest.TestCase):
    """Verifier flags a missing-or-disabled kill-switch as a failure."""

    def kill_switch_task(self) -> tuple[str, str]:
        _, name, body = find_task("kill-switch")
        return name, body

    def run_check(self, env_text: str | None) -> int:
        _, body = self.kill_switch_task()
        m = re.search(r'cmd: "(.*)"\n', body)
        self.assertIsNotNone(m, "kill-switch task has no cmd")
        with tempfile.TemporaryDirectory() as d:
            if env_text is not None:
                Path(d, "gluetun.env").write_text(env_text)
            cmd = m.group(1).replace("{{ radiobox_env_dir }}", d)
            self.assertNotIn("{{", cmd)
            return run_bash(cmd).returncode

    # spec: network-isolation/verifier-flags-a-missing-or-disabled-kill-switch-as-a-failure
    def test_kill_switch_off_fails_the_verifier_with_a_kill_switch_task(self):
        name, body = self.kill_switch_task()
        # The failure is reported under a task that names the kill-switch.
        self.assertIn("kill-switch", name)
        self.assertIn("GLUETUN_FIREWALL=on", name)
        # Nothing on the task swallows a non-zero exit, so it fails the play.
        self.assertNotRegex(body, r"failed_when|ignore_errors")
        self.assertIn("ansible.builtin.shell", body)

        on = "GLUETUN_FIREWALL=on\nFIREWALL=on\n"
        self.assertEqual(self.run_check(on), 0)
        for bad in (
            "GLUETUN_FIREWALL=off\nFIREWALL=on\n",
            "GLUETUN_FIREWALL=on\nFIREWALL=off\n",
            "GLUETUN_FIREWALL=on\n",
            "FIREWALL=on\n",
        ):
            with self.subTest(env=bad):
                self.assertNotEqual(self.run_check(bad), 0)
        with self.subTest(env="missing gluetun.env"):
            self.assertNotEqual(self.run_check(None), 0)


class BbcNamespaceCheckTests(unittest.TestCase):
    """Verify script fails loudly when the bbc namespace is missing."""

    STUB_HEALTHY = r"""
ip() { printf '1: lo: <LOOPBACK>\n2: tun0: <POINTOPOINT>\n'; }
podman() { echo 4242; }
stat() { echo 777; }
export -f ip podman stat
"""

    # spec: network-isolation/verify-script-fails-loudly-when-the-bbc-namespace-is-missing
    def test_missing_or_unbound_bbc_netns_fails_before_the_behaviour_probes(self):
        idx, _, body = find_task("Verify bbc netns exposes lo")
        bridge_idx, _, _ = find_task("Run deploy/satellite/verify.sh")
        # Runs before the verify.sh behaviour probes.
        self.assertLess(idx, bridge_idx)
        self.assertIn("failed_when: netns_bind.rc != 0", body)
        script = block_script(body)

        self.assertEqual(run_bash(script, self.STUB_HEALTHY).returncode, 0)

        missing = r"""
ip() { echo 'Cannot open network namespace "bbc": No such file or directory' >&2; return 1; }
podman() { echo 4242; }
stat() { return 1; }
export -f ip podman stat
"""
        r = run_bash(script, missing)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("bbc netns lacks lo", r.stderr)

        unbound = r"""
ip() { printf '1: lo: <LOOPBACK>\n2: tun0: <POINTOPOINT>\n'; }
podman() { echo 4242; }
stat() { case "$*" in *netns/bbc*) echo 111;; *) echo 222;; esac; }
export -f ip podman stat
"""
        self.assertNotEqual(run_bash(script, unbound).returncode, 0)

        no_gluetun = r"""
ip() { printf '1: lo: <LOOPBACK>\n2: tun0: <POINTOPOINT>\n'; }
podman() { echo 'Error: no such container radiobox-gluetun' >&2; return 125; }
stat() { case "$*" in *netns/bbc*) echo 111;; *) return 1;; esac; }
export -f ip podman stat
"""
        self.assertNotEqual(run_bash(script, no_gluetun).returncode, 0)


if __name__ == "__main__":
    unittest.main()
