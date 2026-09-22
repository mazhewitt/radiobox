"""Run from repo root: python3 -m unittest deploy._lib.tests.test_verify_invasive_flag

Guard for
`.scratch/archive/verify-pi-invasive-probes/01-gate-probe-j-and-fixture-probe-behind-a-flag.md`.

`deploy/satellite/verify.sh` was not read-only on prod: Probe J force-restarted
radiobox-gluetun (and with it bbc-netns, chromium, resolver and both relays),
and the fixture wake probe (ZW6) rewrote /etc/radiobox/wakeword.env into
fixture mode and restarted the wakeword service.

Decision: both are gated behind `RADIOBOX_VERIFY_INVASIVE=1`. A bare
`make verify-pi` / `verify-vm` is read-only and reports both as PASS-skipped;
`make verify-pi-full` / `verify-vm-full` and the post-deploy verify path in
deploy/fusion/deploy.sh pass `-e verify_invasive=true`, which the verification
role turns into the env var.

Dependency-free (textual + behavioural bash sourcing) to match the other deploy
tests run via `python3 -m unittest discover -s deploy/_lib/tests -t .`.
"""

from __future__ import annotations

import os
import re
import subprocess
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]

VERIFY_SH = REPO_ROOT / "deploy/satellite/verify.sh"
MAKEFILE = REPO_ROOT / "Makefile"
DEPLOY_SH = REPO_ROOT / "deploy/fusion/deploy.sh"
VERIFICATION_ROLE = REPO_ROOT / "deploy/ansible/roles/verification/tasks/main.yml"

SKIP_MESSAGE = "invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1)"


def extract_function(text: str, name: str) -> str:
    """Pull a top-level `name() { ... }` block out of a shell script.

    verify.sh cannot be sourced (it runs every probe at import), so the
    behavioural tests source only the function under test.
    """
    start = text.index(f"{name}() {{")
    end = text.index("\n}\n", start) + len("\n}\n")
    return text[start:end]


def run_bash(script: str, *, stubs: "Stubs | None" = None,
             env: dict | None = None) -> subprocess.CompletedProcess:
    # Stubs are exported shell functions, not temp executables on PATH: macOS
    # scans a freshly created executable on its first exec (20-70 s), which
    # pushes stubbed tests past the subprocess timeout. See
    # test_env_failure_preflight.py.
    preamble = stubs.preamble if stubs else ""
    full_env = dict(os.environ)
    full_env.pop("RADIOBOX_VERIFY_INVASIVE", None)
    if env:
        full_env.update(env)
    return subprocess.run(
        ["bash", "-c", preamble + script],
        capture_output=True,
        text=True,
        env=full_env,
        timeout=60,
    )


class Stubs:
    def __init__(self):
        self.preamble = ""

    def add(self, name: str, body: str) -> None:
        body = re.sub(r"\bexit\b", "return", body)
        self.preamble += f"{name}() {{ {body}; }}; export -f {name}; "


def gluetun_harness(stubs: Stubs) -> str:
    """Common preamble for run_gluetun_restart_probes: probe helpers + stubs."""
    text = VERIFY_SH.read_text()
    stubs.add("probe_pass", 'echo "PASS: $1"')
    stubs.add("probe_fail", 'echo "FAIL: $1"; failures=$((failures+1))')
    stubs.add("run_remote_root", 'echo "REMOTE: $1"; return 0')
    stubs.add("wait_for_bbc_rebind", "return 0")
    stubs.add("wait_for_cdp_recovery", 'echo "{}"; return 0')
    stubs.add("wait_for_gluetun_ready", "return 0")
    stubs.add("chromium_container_count", "echo 1")
    return "failures=0; VM_PROVIDER=ssh; " + extract_function(
        text, "run_gluetun_restart_probes"
    )


class GluetunRestartGateTests(unittest.TestCase):
    def test_flag_unset_skips_jkl_without_restarting_gluetun(self):
        stubs = Stubs()
        script = gluetun_harness(stubs) + "\nrun_gluetun_restart_probes\n"
        result = run_bash(script, stubs=stubs)
        out = result.stdout + result.stderr
        self.assertNotIn("systemctl restart radiobox-gluetun", out, out)
        for probe in ("Probe J", "Probe K", "Probe L"):
            self.assertIn(f"PASS: {probe}: skipped — {SKIP_MESSAGE}", out, out)
        self.assertNotIn("FAIL:", out, out)

    def test_flag_set_restarts_gluetun_and_runs_jkl(self):
        stubs = Stubs()
        script = gluetun_harness(stubs) + "\nrun_gluetun_restart_probes\n"
        result = run_bash(script, stubs=stubs,
                          env={"RADIOBOX_VERIFY_INVASIVE": "1"})
        out = result.stdout + result.stderr
        self.assertIn("systemctl restart radiobox-gluetun", out, out)
        self.assertIn("Probe J: bbc netns helper recovered", out, out)
        self.assertIn("Probe K: CDP became reachable", out, out)
        self.assertIn("Probe L: forced restart left exactly one", out, out)
        self.assertNotIn(SKIP_MESSAGE, out, out)

    def test_lima_fixture_skip_branch_is_preserved(self):
        stubs = Stubs()
        # defined in the script body, after the preamble, so it wins over the
        # harness stub
        script = (
            "VM_PROVIDER=lima; " + gluetun_harness(stubs)
            + "\nrun_remote_root() { return 1; }\nVM_PROVIDER=lima\n"
            + "run_gluetun_restart_probes\n"
        )
        result = run_bash(
            script,
            stubs=stubs,
            env={"RADIOBOX_VERIFY_INVASIVE": "1"},
        )
        out = result.stdout + result.stderr
        self.assertIn("Lima vz fixture target", out, out)


class WakewordFixtureGateTests(unittest.TestCase):
    def harness(self, stubs: Stubs) -> str:
        text = VERIFY_SH.read_text()
        stubs.add("probe_pass", 'echo "PASS: $1"')
        stubs.add("probe_fail", 'echo "FAIL: $1"; failures=$((failures+1))')
        stubs.add("wakeword_fixture_roundtrip_probe",
                  'echo "FIXTURE PROBE RAN"; return 0')
        return "failures=0; " + extract_function(
            text, "run_wakeword_fixture_probe"
        )

    def test_flag_unset_never_invokes_the_fixture_probe(self):
        stubs = Stubs()
        result = run_bash(
            self.harness(stubs) + "\nrun_wakeword_fixture_probe\n", stubs=stubs
        )
        out = result.stdout + result.stderr
        self.assertNotIn("FIXTURE PROBE RAN", out, out)
        self.assertIn(f"PASS: Probe ZW6: skipped — {SKIP_MESSAGE}", out, out)

    def test_flag_set_invokes_the_fixture_probe(self):
        stubs = Stubs()
        result = run_bash(
            self.harness(stubs) + "\nrun_wakeword_fixture_probe\n",
            stubs=stubs,
            env={"RADIOBOX_VERIFY_INVASIVE": "1"},
        )
        out = result.stdout + result.stderr
        self.assertIn("FIXTURE PROBE RAN", out, out)
        self.assertIn("Probe ZW6: fixture-mode wakeword round-trip", out, out)
        self.assertNotIn(SKIP_MESSAGE, out, out)

    def test_verify_sh_calls_the_gated_wrappers_not_the_raw_block(self):
        text = VERIFY_SH.read_text()
        self.assertIn("\nrun_gluetun_restart_probes\n", text)
        self.assertIn("\nrun_wakeword_fixture_probe\n", text)
        # the resolver VPN settle stays after the (possibly no-op) restart
        self.assertIn("wait_for_resolver_vpn_ready || true", text)


class WiringTests(unittest.TestCase):
    def test_verification_role_derives_the_env_var_from_verify_invasive(self):
        text = VERIFICATION_ROLE.read_text()
        self.assertIn("RADIOBOX_VERIFY_INVASIVE", text)
        self.assertIn("verify_invasive", text)
        self.assertIn("default(false)", text)

    def test_makefile_has_full_targets_and_plain_targets_stay_read_only(self):
        text = MAKEFILE.read_text()
        lines = text.splitlines()

        def recipe_for(target: str) -> str:
            for i, line in enumerate(lines):
                if line.startswith(f"{target}:"):
                    body = [line]
                    for nxt in lines[i + 1:]:
                        if nxt.startswith("\t"):
                            body.append(nxt)
                        else:
                            break
                    return "\n".join(body)
            raise AssertionError(f"no target {target} in Makefile")

        for target in ("verify-pi-full", "verify-vm-full"):
            recipe = recipe_for(target)
            self.assertIn("verify_invasive=true", recipe, recipe)
            self.assertIn("INVASIVE", recipe, recipe)

        for target in ("verify-pi", "verify-vm"):
            recipe = recipe_for(target)
            self.assertNotIn("verify_invasive", recipe, recipe)
            self.assertNotIn("INVASIVE", recipe, recipe)
            self.assertIn("read-only", recipe, recipe)
            self.assertIn(".PHONY", text)
            self.assertIn(f"{target}-full", text)

    def test_deploy_sh_verify_paths_are_invasive(self):
        text = DEPLOY_SH.read_text()
        self.assertEqual(
            text.count("verify_invasive=true"),
            2,
            "both the post-deploy verify and the explicit `verify` mode must "
            "run verify.yml invasively",
        )
        # the deploy/bootstrap/update invocations stay untouched
        for call in ("run_playbook bootstrap.yml", "run_playbook update.yml",
                     'run_playbook "$selected_playbook"'):
            self.assertIn(call, text, call)


if __name__ == "__main__":
    unittest.main()


class TestAllGateTests(unittest.TestCase):
    def test_vm_gate_runs_verify_sh_invasively(self):
        # `make test-vm` / `test-all` is the only automated proof of recovery
        # (Probe J/K/L, ZW6); it must not silently lose that coverage.
        text = (REPO_ROOT / "deploy/test-all.sh").read_text()
        line = next(
            l for l in text.splitlines() if 'bash "$REPO_ROOT/deploy/satellite/verify.sh"' in l
        )
        self.assertIn("RADIOBOX_VERIFY_INVASIVE=1", line)
