"""Run from repo root: python3 -m unittest deploy._lib.tests.test_verify_bbc_userinfo_uk_eligible_pass

Probe A in deploy/satellite/verify.sh judges UK eligibility the way BBC does:
it fetches https://www.bbc.co.uk/userinfo inside the `bbc` netns, requires
`X-Ip_is_uk_combined == yes`, and reports `X-Country` with the pass.

verify.sh cannot be sourced (it runs every probe at load), so the test runs
`fetch_bbc_uk_eligibility` plus the Probe A block lifted from the script,
with `run_remote_root` stubbed to record the command and answer for BBC.
"""

from __future__ import annotations

import os
import tempfile
import unittest

from deploy._lib.tests.test_verify_invasive_flag import (
    VERIFY_SH, Stubs, extract_function, run_bash,
)


PROBE_A_START = 'if [[ "$namespace_present" == true ]]; then\n  if bbc_probe='
PROBE_A_END = "\nfi\n\nhost_lan_ip="


def probe_a_block(text: str) -> str:
    start = text.index(PROBE_A_START)
    end = text.index(PROBE_A_END, start) + len("\nfi\n")
    return text[start:end]


def run_probe_a(userinfo_body: str) -> tuple[str, str]:
    stubs = Stubs()
    stubs.add(
        "run_remote_root",
        'printf "%s\\n" "$1" >> "$CMD_LOG"; '
        'case "$1" in *userinfo*) printf "%s" "$USERINFO_BODY";; esac',
    )
    stubs.add("probe_pass", 'echo "PASS $*"')
    stubs.add("probe_fail", 'echo "FAIL $*"')
    text = VERIFY_SH.read_text()
    script = (
        extract_function(text, "fetch_bbc_uk_eligibility")
        + "namespace_present=true\n"
        + probe_a_block(text)
    )
    with tempfile.TemporaryDirectory() as d:
        log = os.path.join(d, "cmds")
        result = run_bash(
            script, stubs=stubs,
            env={"CMD_LOG": log, "USERINFO_BODY": userinfo_body},
        )
        with open(log) as f:
            commands = f.read()
    return result.stdout, commands


class BbcJudgesEgressUkEligibleTests(unittest.TestCase):
    # spec: network-isolation/bbc-judges-the-bbc-egress-uk-eligible
    def test_uk_combined_yes_passes_and_reports_x_country(self):
        out, commands = run_probe_a(
            '{"X-Ip_is_uk_combined": "yes", "X-Country": "gb"}'
        )

        # WHEN: curl -fsSL --max-time 10 .../userinfo runs inside the bbc netns
        userinfo_cmds = [c for c in commands.splitlines() if "userinfo" in c]
        self.assertEqual(len(userinfo_cmds), 1, commands)
        cmd = userinfo_cmds[0]
        self.assertTrue(cmd.startswith("ip netns exec bbc curl -fsSL --max-time 10 "), cmd)
        self.assertIn("https://www.bbc.co.uk/userinfo", cmd)

        # THEN: X-Ip_is_uk_combined == yes is a pass; AND X-Country is reported
        pass_lines = [l for l in out.splitlines() if l.startswith("PASS Probe A")]
        self.assertEqual(len(pass_lines), 1, out)
        self.assertIn("X-Ip_is_uk_combined=yes", pass_lines[0])
        self.assertIn("X-Country=gb", pass_lines[0])
        self.assertNotIn("FAIL", out)


if __name__ == "__main__":
    unittest.main()
