"""Run from repo root: python3 -m unittest deploy._lib.tests.test_verify_play_smoke_message

Probe S9 (`run_play_smoke_probe` in deploy/satellite/verify.sh) must name the
regression when `/play` breaks its contract, not print a generic "smoke
failed". Ticket .scratch/spec-trace-followups/20 unit 8.
"""

from __future__ import annotations

import unittest

from deploy._lib.tests.test_verify_invasive_flag import (
    VERIFY_SH, Stubs, extract_function, run_bash,
)


def run_s9(body: str) -> str:
    stubs = Stubs()
    stubs.add("run_remote_root", f"printf '%s' '{body}'")
    stubs.add("probe_pass", 'echo "PASS: $*"')
    stubs.add("probe_fail", 'echo "FAIL: $*"')
    stubs.add("sleep", ":")
    fn = extract_function(VERIFY_SH.read_text(), "run_play_smoke_probe")
    result = run_bash(
        fn + "\nrun_play_smoke_probe\n",
        stubs=stubs,
        env={"RADIOBOX_VERIFY_INVASIVE": "1", "RESOLVER_LOG_HINT": "LOGHINT"},
    )
    return result.stdout


class PlaySmokeFailureMessageTests(unittest.TestCase):
    # spec: resolver-packaging/verifier-fails-when-play-returns-a-stream-url
    def test_stream_url_regression_is_named_in_the_failure(self):
        out = run_s9('{"state":"playing","stream_url":"http://x"}')
        fail_lines = [l for l in out.splitlines() if l.startswith("FAIL: Probe S9")]
        self.assertEqual(len(fail_lines), 1, out)
        self.assertIn("stream_url should not be in response", fail_lines[0])
        self.assertIn("LOGHINT", fail_lines[0])

    def test_missing_state_is_named_in_the_failure(self):
        out = run_s9('{"foo":1}')
        self.assertIn("missing state", out)
        self.assertIn("FAIL: Probe S9", out)

    def test_good_body_still_passes(self):
        out = run_s9('{"state":"playing"}')
        self.assertIn("PASS: Probe S9: POST /play live_radio smoke returns 200", out)
        self.assertNotIn("FAIL", out)


if __name__ == "__main__":
    unittest.main()
