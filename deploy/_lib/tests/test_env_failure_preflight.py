"""Run from repo root: python3 -m unittest deploy._lib.tests.test_env_failure_preflight

Guard for `.scratch/vm-test-suite-gaps/01-env-failures-misreport.md`.

Defect 1: when VM_HOST goes stale (DHCP moved the guest), the NEGATIVE probes
(`Probe I` "CDP is not exposed on the guest LAN address", `Probe Z3` "Piper is
loopback-only") pass vacuously — an unresolvable hostname makes an
unreachability assertion trivially true. A negative probe must not read green
unless a positive control against the same host has succeeded.

Defect 2: `verify.sh` skips the wake-word fixture round trip when the ASR
backend is unreachable, but `tests/wakeword-fixture-e2e.sh` (and its live
siblings) had no such guard and failed the whole gate with no diagnostic. The
reachability check moves into `deploy/lib/remote.sh` and both call it.

Dependency-free (textual + behavioural bash sourcing) to match the other deploy
tests run via `python3 -m unittest discover`.
"""

from __future__ import annotations

import os
import re
import subprocess
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]

REMOTE_SH = REPO_ROOT / "deploy/lib/remote.sh"
VERIFY_SH = REPO_ROOT / "deploy/satellite/verify.sh"
TEST_ALL_SH = REPO_ROOT / "deploy/test-all.sh"

# Every standalone e2e script that drives the ASR-mandatory /listen path.
ASR_DRIVING_E2E = [
    REPO_ROOT / "deploy/satellite/tests/wakeword-fixture-e2e.sh",
    REPO_ROOT / "deploy/satellite/tests/wakeword-stop-fixture-e2e.sh",
    REPO_ROOT / "deploy/satellite/tests/wake-stop-live-e2e.sh",
    REPO_ROOT / "deploy/satellite/tests/wake-search-live-radio-resume-e2e.sh",
]
# The ASR skip block lives once in the shared e2e lib (e2e_require_asr); each
# ASR-driving script sources the lib and calls it.
E2E_LIB_SH = REPO_ROOT / "deploy/satellite/tests/_e2e_lib.sh"


def run_bash(script: str, *, stubs: "StubDir | None" = None) -> subprocess.CompletedProcess:
    # Stubs are exported shell functions, not temp executables on PATH: macOS
    # scans a freshly created executable on its first exec (measured 20-70 s
    # per new stub, 5 ms thereafter), which pushed each stubbed test past the
    # subprocess timeout. `export -f` reaches the inner `bash -c` the helpers
    # spawn, and `command -v nc` resolves an exported function.
    preamble = stubs.preamble if stubs else ""
    return subprocess.run(
        ["bash", "-c", preamble + script],
        capture_output=True,
        text=True,
        env=dict(os.environ),
        timeout=60,
    )


class StubDir:
    """Fake `nc` (etc.) as exported bash functions prepended to the script."""

    def __init__(self):
        self.preamble = ""

    def add(self, name: str, body: str) -> None:
        # `exit N` in a function would end the whole test shell; a stub's
        # verdict is its return code.
        body = re.sub(r"\bexit\b", "return", body)
        self.preamble += f"{name}() {{ {body}; }}; export -f {name}; "

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        pass


class RemoteHelpersTests(unittest.TestCase):
    def test_remote_sh_defines_the_shared_helpers(self):
        text = REMOTE_SH.read_text()
        for fn in ("asr_reachable", "require_guest_answers", "guest_answers"):
            self.assertIn(
                f"{fn}()",
                text,
                f"deploy/lib/remote.sh must define {fn} so verify.sh and the "
                f"standalone e2e scripts share one reachability check",
            )

    def test_require_guest_answers_succeeds_when_the_guest_answers(self):
        with StubDir() as stub:
            stub.add("nc", "exit 0")
            result = run_bash(
                f"source {REMOTE_SH}; require_guest_answers localhost 8080; "
                f"echo RC=$?",
                stubs=stub,
            )
        self.assertIn("RC=0", result.stdout, result.stderr)

    def test_require_guest_answers_reports_a_host_that_does_not_answer(self):
        with StubDir() as stub:
            stub.add("nc", "exit 1")
            result = run_bash(
                f"source {REMOTE_SH}; require_guest_answers localhost 8080; "
                f"echo RC=$?",
                stubs=stub,
            )
        combined = result.stdout + result.stderr
        self.assertIn("RC=1", combined, combined)
        self.assertIn("VM_HOST=localhost", combined)
        self.assertIn("does not answer", combined)
        self.assertIn("the guest may have changed IP", combined)

    def test_require_guest_answers_reports_an_unresolvable_host(self):
        with StubDir() as stub:
            stub.add("nc", "exit 0")
            result = run_bash(
                f"source {REMOTE_SH}; "
                f"require_guest_answers no-such-host.invalid 8080; echo RC=$?",
                stubs=stub,
            )
        combined = result.stdout + result.stderr
        self.assertIn("RC=1", combined, combined)
        self.assertIn("does not resolve", combined)
        self.assertIn("the guest may have changed IP", combined)

    def test_asr_reachable_follows_the_guest_side_nc_result(self):
        preamble = (
            f"source {REMOTE_SH}; "
            "run_remote_root() { bash -c \"$1\"; }; "
        )
        with StubDir() as stub:
            stub.add("nc", "exit 0")
            ok = run_bash(
                preamble + "asr_reachable http://192.168.1.2:8645/asr; echo RC=$?",
                stubs=stub,
            )
        self.assertIn("RC=0", ok.stdout + ok.stderr, ok.stderr)

        with StubDir() as stub:
            stub.add("nc", "exit 1")
            bad = run_bash(
                preamble + "asr_reachable http://192.168.1.2:8645/asr; echo RC=$?",
                stubs=stub,
            )
        self.assertIn("RC=1", bad.stdout + bad.stderr, bad.stderr)

    def test_asr_reachable_reports_unknown_for_an_unreadable_url(self):
        # ASR is mandatory on every host, so an empty URL means remote_asr_url
        # could not read it (ssh to the guest failed). That must never read as
        # "reachable" (critic finding 2026-09-20: a down guest fell through to
        # the live round trip and misreported as a missing fixture).
        with StubDir() as stub:
            stub.add("nc", "exit 0")
            result = run_bash(
                f"source {REMOTE_SH}; run_remote_root() {{ bash -c \"$1\"; }}; "
                "asr_reachable ''; echo RC=$?; asr_reachable 'garbage'; echo RC=$?",
                stubs=stub,
            )
        combined = result.stdout + result.stderr
        self.assertEqual(combined.count("RC=2"), 2, combined)

    def test_remote_asr_url_is_empty_when_ssh_fails_and_the_guard_skips_as_guest_down(self):
        # Simulate ssh failure end to end: remote_asr_url -> "" -> asr_reachable -> 2.
        result = run_bash(
            f"source {REMOTE_SH}; run_remote_root() {{ return 255; }}; "
            "u=\"$(remote_asr_url || true)\"; echo \"URL=[$u]\"; asr_reachable \"$u\"; echo RC=$?",
        )
        combined = result.stdout + result.stderr
        self.assertIn("URL=[]", combined, combined)
        self.assertIn("RC=2", combined, combined)
        # and the shared e2e guard routes rc 2 to the guest-down skip, exit 0
        lib = E2E_LIB_SH.read_text()
        self.assertIn("asr_rc -eq 2", lib)
        self.assertIn("could not read RADIOBOX_ASR_URL from the guest", lib)
        guarded = subprocess.run(
            ["bash", "-c",
             f"set -euo pipefail; VM_HOST=h VM_USER=u _E2E_DEFER_TARGET_LOAD=1; "
             f"source {E2E_LIB_SH}; run_remote_root() {{ return 255; }}; "
             "e2e_require_asr; echo FELL_THROUGH"],
            capture_output=True, text=True, timeout=30,
        )
        self.assertEqual(guarded.returncode, 0, guarded.stderr)
        self.assertIn("skip: could not read RADIOBOX_ASR_URL from the guest", guarded.stderr)
        self.assertNotIn("FELL_THROUGH", guarded.stdout)

    def test_asr_reachable_is_silent(self):
        with StubDir() as stub:
            stub.add("nc", "exit 1")
            result = run_bash(
                f"source {REMOTE_SH}; run_remote_root() {{ bash -c \"$1\"; }}; "
                f"asr_reachable http://192.168.1.2:8645/asr",
                stubs=stub,
            )
        self.assertEqual("", result.stdout.strip())


class VerifyProbeGateTests(unittest.TestCase):
    def setUp(self):
        self.text = VERIFY_SH.read_text()

    def test_verify_uses_the_shared_asr_helper_not_an_inline_nc(self):
        self.assertIn("asr_reachable", self.text)
        self.assertNotIn(
            "nc -z -w 2",
            self.text,
            "the inline ASR nc check must move into deploy/lib/remote.sh",
        )

    def test_zw6_skip_message_is_preserved(self):
        self.assertIn(
            "Probe ZW6: skipped — RADIOBOX_ASR_URL is unreachable from this host",
            self.text,
        )

    def _probe_block(self, marker: str) -> str:
        """The `if`-block containing the named probe's LAN exposure branch."""
        idx = self.text.index(marker)
        start = self.text.rindex("\nif ", 0, idx)
        end = self.text.index("\nfi\n", idx)
        return self.text[start:end]

    def test_probe_i_requires_a_positive_control(self):
        block = self._probe_block(
            "Probe I: CDP is not exposed on the guest LAN address"
        )
        self.assertIn(
            "guest_answers",
            block,
            "Probe I is a NEGATIVE assertion: it must not pass unless a "
            "positive control against the same host has succeeded",
        )
        self.assertIn("Probe I: skipped — no positive control", block)

    def test_probe_z3_requires_a_positive_control(self):
        block = self._probe_block(
            "Probe Z3: Piper /health is loopback-only and not exposed on"
        )
        self.assertIn("guest_answers", block)
        self.assertIn("Probe Z3: skipped — no positive control", block)

    def test_missing_positive_control_is_reported_as_a_failure(self):
        for probe in ("Probe I", "Probe Z3"):
            marker = f'probe_fail "{probe}: skipped — no positive control'
            self.assertIn(
                marker,
                self.text,
                f"{probe} with no positive control must FAIL, not PASS — an "
                f"untestable negative assertion must never read green",
            )


class StandaloneE2eAsrGuardTests(unittest.TestCase):
    def test_every_listen_driving_e2e_skips_when_asr_is_unreachable(self):
        lib = E2E_LIB_SH.read_text()
        self.assertIn("asr_reachable", lib, "the shared e2e guard must use asr_reachable")
        self.assertIn(
            "run 'make asr-server-dev' on the laptop",
            lib,
            "the skip must name the real cause",
        )
        self.assertIn("skip: ASR unreachable at", lib, "follow the skip convention")
        for path in ASR_DRIVING_E2E:
            text = path.read_text()
            self.assertIn("_e2e_lib.sh", text, f"{path.name}: must source the shared e2e lib")
            self.assertRegex(
                text,
                r"(?m)^e2e_require_asr$",
                f"{path.name}: /listen is ASR-mandatory — guard it with e2e_require_asr",
            )


class TestAllPreflightTests(unittest.TestCase):
    def test_vm_stage_preflights_the_guest_before_any_probe(self):
        text = TEST_ALL_SH.read_text()
        self.assertIn(
            "require_guest_answers",
            text,
            "the VM stage must assert VM_HOST resolves and answers before "
            "running probes that interpret unreachability themselves",
        )
        preflight = text.index("require_guest_answers")
        # 11-C: the gate's first probe is the verify playbook (which calls
        # verify.sh after the role's state checks).
        first_probe = text.index("ansible-playbook verify.yml")
        self.assertLess(
            preflight,
            first_probe,
            "the preflight must run BEFORE the verify playbook",
        )


if __name__ == "__main__":
    unittest.main()
