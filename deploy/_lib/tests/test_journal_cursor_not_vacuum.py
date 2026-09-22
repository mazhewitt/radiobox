"""Run from repo root: python3 -m unittest deploy._lib.tests.test_journal_cursor_not_vacuum

Guard for `.scratch/archive/verify-pi-wipes-onbox-journal/01-verify-sh-vacuums-journal.md`.

`journalctl --rotate; journalctl --vacuum-time=1s` was used to make the
following `--since '60 seconds ago'` polls start clean. The vacuum deletes
EVERY archived journal file on the host — on 2026-09-04 a `make verify-pi`
run wiped 34 days of prod journal on the Pi. The replacement is a journal
CURSOR captured before the restart plus `--after-cursor=` on the polls, which
deletes nothing.

Kept dependency-free (textual parse) to match the other deploy tests run via
`python3 -m unittest discover`.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]

# Every script that carried the rotate+vacuum pair.
SCRIPTS = [
    REPO_ROOT / "deploy/satellite/verify.sh",
    REPO_ROOT / "deploy/satellite/tests/wakeword-fixture-e2e.sh",
    REPO_ROOT / "deploy/satellite/tests/wakeword-stop-fixture-e2e.sh",
    REPO_ROOT / "deploy/satellite/tests/wake-stop-live-e2e.sh",
    REPO_ROOT / "deploy/satellite/tests/wake-search-live-radio-resume-e2e.sh",
]

# The subset whose remote block actually polls the journal after the action,
# and therefore needs a cursor. wake-search-live-radio-resume-e2e.sh has no
# `journalctl -u` assertion in its block at all — for that script the correct
# fix is deletion of the rotate+vacuum pair with no replacement, so requiring
# a cursor there would force dead code.
SCRIPTS_WITH_JOURNAL_POLL = [p for p in SCRIPTS if p.name != "wake-search-live-radio-resume-e2e.sh"]

MAKEFILE = REPO_ROOT / "Makefile"

SINCE_RE = re.compile(r"--since\s+'\d+ seconds ago'")


class JournalCursorNotVacuumTests(unittest.TestCase):
    def test_scripts_exist(self):
        for p in SCRIPTS:
            self.assertTrue(p.exists(), f"missing script: {p}")

    def test_no_journal_rotate_or_vacuum_anywhere(self):
        for p in SCRIPTS:
            text = p.read_text()
            self.assertTrue(
                "--vacuum-time" not in text,
                f"{p.name}: journalctl --vacuum-time deletes EVERY archived journal "
                f"file on the host — use a cursor instead",
            )
            self.assertTrue(
                "journalctl --rotate" not in text,
                f"{p.name}: journalctl --rotate is part of the same sledgehammer — "
                f"use a cursor instead",
            )

    def test_cursor_is_captured_and_consumed(self):
        for p in SCRIPTS_WITH_JOURNAL_POLL:
            text = p.read_text()
            self.assertTrue(
                "--show-cursor" in text,
                f"{p.name}: must capture a journal cursor before the restart/action",
            )
            self.assertTrue(
                "--after-cursor" in text,
                f"{p.name}: journal polls must read forward from the captured cursor",
            )

    def test_cursor_capture_has_an_empty_fallback(self):
        """An empty cursor makes journalctl fail with 'Failed to seek to cursor:
        Invalid argument' (verified on the Fusion dev VM, systemd 257), so the
        capture must degrade to the old --since form rather than hard-fail."""
        for p in SCRIPTS_WITH_JOURNAL_POLL:
            text = p.read_text()
            self.assertTrue(
                "journal_since()" in text,
                f"{p.name}: expected a journal_since() helper wrapping the "
                f"cursor/--since fallback",
            )

    def test_no_bare_since_window_polls_remain(self):
        """The time-window polls are what the vacuum existed to make reliable;
        with a cursor they must all be gone. The only permitted --since is the
        fallback inside journal_since()."""
        for p in SCRIPTS:
            text = p.read_text()
            for lineno, line in enumerate(text.splitlines(), 1):
                if not SINCE_RE.search(line):
                    continue
                self.assertTrue(
                    "journal_since()" in text,
                    f"{p.name}:{lineno}: stray --since window poll: {line.strip()}",
                )
                self.assertTrue(
                    "journalctl -u " not in line,
                    f"{p.name}:{lineno}: per-unit poll still uses a --since window "
                    f"instead of --after-cursor: {line.strip()}",
                )

    def test_makefile_marks_the_invasive_verify_target(self):
        # The invasiveness moved off `verify-pi` onto `verify-pi-full` when the
        # restart probes were gated behind RADIOBOX_VERIFY_INVASIVE=1
        # (`.scratch/archive/verify-pi-invasive-probes/01-...`, guarded in
        # test_verify_invasive_flag.py). The help text must still say INVASIVE
        # on whichever target actually restarts prod units.
        lines = MAKEFILE.read_text().splitlines()
        for target in ("verify-pi", "verify-pi-full"):
            help_lines = [l for l in lines if l.startswith(f"{target}:")]
            self.assertEqual(
                len(help_lines), 1, f"expected exactly one {target}: target"
            )
            self.assertIn("##", help_lines[0], f"{target} must keep the ## help convention")
        self.assertIn(
            "INVASIVE",
            [l for l in lines if l.startswith("verify-pi-full:")][0],
            "verify-pi-full restarts prod units and runs a fixture wake probe — "
            "the help text must say so",
        )
        self.assertNotIn(
            "INVASIVE",
            [l for l in lines if l.startswith("verify-pi:")][0],
            "a bare verify-pi is read-only now",
        )


if __name__ == "__main__":
    unittest.main()
