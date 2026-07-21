"""Run from repo root: python3 -m unittest deploy._lib.tests.test_whatsapp_pair
via: python3 -m unittest discover -s deploy/_lib/tests -t .

whatsapp-pair.sh: behavioural tests for the QR-pairing helper that ssh's into
a target host, (re)starts the radiobox-whatsapp bridge, scrapes the latest QR
from the journal, and renders it as a PNG locally.

The script is exercised through a fully faked ssh/qrencode/open stack so that
every assertion is driven by log files — no network, no real systemd, no QR
binary needed.  See the FAKE_* env vars in each test method.
"""

from __future__ import annotations

import os
import subprocess
import tempfile
import time
from pathlib import Path
from unittest import TestCase, main

REPO_ROOT = Path(__file__).resolve().parents[3]
SCRIPT = REPO_ROOT / "deploy/scripts/whatsapp-pair.sh"

# QR payload the fake ssh will echo back once the poll threshold is reached.
_FAKE_QR = "2@AAA,BBB,CCC,DDD"


# ---------------------------------------------------------------------------
# Fake executables
# ---------------------------------------------------------------------------

_FAKE_SSH = r"""#!/usr/bin/env bash
# Fake ssh — logs every invocation and branches on the remote command.
LOG="${FAKE_LOG:-/dev/null}"
printf 'ssh %s\n' "$*" >> "$LOG"

# Extract the remote command (last argument, stripped of surrounding quotes).
_CMD="${@: -1}"
_CMD="${_CMD#\'}"
_CMD="${_CMD%\'}"

if [[ "$_CMD" == *"systemctl restart radiobox-whatsapp.service"* ]] || \
   [[ "$_CMD" == *"systemctl start radiobox-whatsapp.service"* ]]; then
    # (re)start: log and succeed. The real script captures the REMOTE
    # wall-clock from this same invocation to anchor its journal window,
    # so echo a fixed, recognisable timestamp.
    printf '%s\n' "2026-07-21 14:55:00"
    exit 0
fi

if [[ "$_CMD" == *"journalctl"* ]]; then
    # Poll path: read / increment a counter file, echo QR only at threshold.
    _CF="${FAKE_POLL_COUNTER:-/tmp/.fake_poll_counter}"
    _THRESH="${FAKE_QR_AT_POLL:-never}"
    _N=$(cat "$_CF" 2>/dev/null || true)
    _N=${_N:-0}
    _N=$(( _N + 1 ))
    printf '%d\n' "$_N" > "$_CF"
    if [[ "$_THRESH" != "never" ]] && [[ "$_N" -ge "$_THRESH" ]]; then
        printf '%s\n' "2@AAA,BBB,CCC,DDD"
    fi
    exit 0
fi

exit 0
"""

_FAKE_QRENCODE = r"""#!/usr/bin/env bash
LOG="${FAKE_LOG:-/dev/null}"
printf 'qrencode %s\n' "$*" >> "$LOG"
exit 0
"""

_FAKE_OPEN = r"""#!/usr/bin/env bash
LOG="${FAKE_LOG:-/dev/null}"
printf 'open %s\n' "$*" >> "$LOG"
exit 0
"""


# ---------------------------------------------------------------------------
# Tests
# ---------------------------------------------------------------------------

class WhatsAppPairTests(TestCase):
    """Behavioural tests for whatsapp-pair.sh using a faked ssh stack."""

    def setUp(self) -> None:
        self._tmpdir = tempfile.TemporaryDirectory()
        self._bin = Path(self._tmpdir.name) / "bin"
        self._bin.mkdir()
        # Write fake executables and make them runnable.
        for name, contents in (
            ("ssh", _FAKE_SSH),
            ("qrencode", _FAKE_QRENCODE),
            ("open", _FAKE_OPEN),
        ):
            fake_path = self._bin / name
            fake_path.write_text(contents)
            fake_path.chmod(0o755)
        self._fake_log = Path(self._tmpdir.name) / "fake.log"
        self._fake_log.touch()
        self._counter = Path(self._tmpdir.name) / ".poll_counter"
        self._env = {
            **os.environ,
            "PATH": f"{self._bin}:{os.environ.get('PATH', '')}",
            "FAKE_LOG": str(self._fake_log),
            "FAKE_POLL_COUNTER": str(self._counter),
            "WHATSAPP_QR_FILE": str(Path(self._tmpdir.name) / "qr.png"),
        }

    def tearDown(self) -> None:
        self._tmpdir.cleanup()

    # -- real-world scenarios ------------------------------------------------

    def test_uses_systemctl_restart_not_start(self):
        """The script must call `systemctl restart`, not `start`."""
        self._env["FAKE_QR_AT_POLL"] = "1"
        result = subprocess.run(
            ["bash", str(SCRIPT), "fake-target"],
            env=self._env,
            capture_output=True,
            text=True,
            timeout=20,
        )
        self.assertEqual(result.returncode, 0,
                         f"expected success; stderr={result.stderr!r}")
        log = self._fake_log.read_text()
        self.assertIn("systemctl restart radiobox-whatsapp.service", log,
                       "ssh must have been called with `systemctl restart`")
        self.assertNotIn("systemctl start radiobox-whatsapp.service", log,
                         "ssh must NOT have been called with `systemctl start`")

    def test_polls_until_qr_appears_and_renders_it(self):
        """QR appears on the 3rd poll; script renders it and warns to scan."""
        self._env["FAKE_QR_AT_POLL"] = "3"
        self._env["WHATSAPP_QR_POLL_SECS"] = "6"
        result = subprocess.run(
            ["bash", str(SCRIPT), "fake-target"],
            env=self._env,
            capture_output=True,
            text=True,
            timeout=20,
        )
        self.assertEqual(result.returncode, 0,
                         f"expected success; stderr={result.stderr!r}")
        log = self._fake_log.read_text()
        journal_count = log.count("journalctl")
        self.assertGreaterEqual(journal_count, 3,
                                f"expected ≥3 journalctl polls, got {journal_count}")
        self.assertIn("2@AAA,BBB,CCC,DDD", log,
                       "qrencode must have received the QR payload")
        # The epilogue tells the user to scan within ~30 seconds.
        self.assertRegex(result.stdout, r"(?s)scan.*30|30.*scan",
                         f"stdout must warn about scanning within ~30s; "
                         f"stdout={result.stdout!r}")

    def test_exits_3_when_no_qr_appears_within_poll_budget(self):
        """No QR ever → exit 3, no 'restart it and retry' in stderr."""
        self._env["FAKE_QR_AT_POLL"] = "never"
        self._env["WHATSAPP_QR_POLL_SECS"] = "6"
        result = subprocess.run(
            ["bash", str(SCRIPT), "fake-target"],
            env=self._env,
            capture_output=True,
            text=True,
            timeout=20,
        )
        self.assertEqual(result.returncode, 3,
                         f"expected exit 3; got {result.returncode}; "
                         f"stderr={result.stderr!r}")
        self.assertNotIn("restart it and retry", result.stderr.lower(),
                         "stderr must not tell user to restart manually")
        log = self._fake_log.read_text()
        journal_count = log.count("journalctl")
        self.assertGreaterEqual(journal_count, 2,
                                f"expected ≥2 polls before giving up, "
                                f"got {journal_count}")

    def test_journal_polls_anchor_at_restart_timestamp(self):
        """Polls must --since the remote restart timestamp, not a sliding
        '30 sec ago' window — a sliding window can capture a QR emitted by
        the OLD process life in its last seconds and render it stale
        (.scratch/whatsapp-bridge-stability/02, 'stale rendered QR')."""
        self._env["FAKE_QR_AT_POLL"] = "1"
        result = subprocess.run(
            ["bash", str(SCRIPT), "fake-target"],
            env=self._env,
            capture_output=True,
            text=True,
            timeout=20,
        )
        self.assertEqual(result.returncode, 0,
                         f"expected success; stderr={result.stderr!r}")
        log = self._fake_log.read_text()
        self.assertIn("--since '2026-07-21 14:55:00'", log,
                      "journal polls must anchor --since at the timestamp "
                      "returned by the restart invocation")
        self.assertNotIn("30 sec ago", log,
                         "sliding '30 sec ago' window must be gone")

    def test_no_args_exits_2_with_usage(self):
        """Zero arguments → usage on stderr, exit 2."""
        result = subprocess.run(
            ["bash", str(SCRIPT)],
            env=self._env,
            capture_output=True,
            text=True,
            timeout=20,
        )
        self.assertEqual(result.returncode, 2,
                         f"expected exit 2; got {result.returncode}")
        self.assertIn("Usage:", result.stderr)

    def test_missing_qrencode_exits_1(self):
        """qrencode absent from PATH → exit 1 before any ssh happens."""
        (self._bin / "qrencode").unlink()
        # Restrict PATH to the fake bin + core system dirs so a Homebrew
        # qrencode (/opt/homebrew/bin) can't satisfy the check.
        self._env["PATH"] = f"{self._bin}:/usr/bin:/bin"
        result = subprocess.run(
            ["bash", str(SCRIPT), "fake-target"],
            env=self._env,
            capture_output=True,
            text=True,
            timeout=20,
        )
        self.assertEqual(result.returncode, 1,
                         f"expected exit 1; got {result.returncode}; "
                         f"stderr={result.stderr!r}")
        self.assertEqual(self._fake_log.read_text(), "",
                         "no ssh call must happen before the qrencode check")

    # -- pairing-override flag lifecycle (.scratch/whatsapp-bridge-stability/01)
    # -------------------------------------------------------------------------
    # Once the ExecCondition paired-state gate lands, an unpaired unit
    # DECLINES a plain restart unless the pairing path passes the override.
    # The script must: (1) reset-failed BEFORE creating the flag (a churned
    # unpaired unit may have hit its StartLimitBurst and sit in
    # start-limit-hit, which would refuse even the deliberate pairing
    # restart); (2) create the flag file BEFORE the restart (else the
    # restart itself would decline). On the exit-3 (no-QR) path the flag is
    # removed (nothing to scan, no reason to hold the override open). On
    # success the flag is deliberately LEFT IN PLACE -- the human still needs
    # to scan, and possibly re-restart, within the check script's own
    # self-expiry window (~15 min); removing it the instant this script
    # exits would re-arm the decline mid-scan.

    def _log_lines(self) -> list[str]:
        return self._fake_log.read_text().splitlines()

    def _first_index(self, log_lines, predicate, what="matching ssh invocation"):
        for i, line in enumerate(log_lines):
            if predicate(line):
                return i
        self.fail(f"no {what} found in log: {log_lines!r}")

    def test_resets_failed_state_before_creating_pairing_flag(self):
        """A churned unpaired unit may be sitting in start-limit-hit (its
        StartLimitBurst consumed by declined starts) -- reset-failed clears
        that so the deliberate pairing restart isn't itself refused. Must
        run before the flag is created (and is a harmless no-op when the
        unit isn't in a failed state)."""
        self._env["FAKE_QR_AT_POLL"] = "1"
        result = subprocess.run(
            ["bash", str(SCRIPT), "fake-target"],
            env=self._env,
            capture_output=True,
            text=True,
            timeout=20,
        )
        self.assertEqual(result.returncode, 0,
                         f"expected success; stderr={result.stderr!r}")
        log_lines = self._log_lines()
        reset_failed_idx = self._first_index(
            log_lines, lambda l: "reset-failed" in l, "reset-failed invocation"
        )
        flag_create_idx = self._first_index(
            log_lines,
            lambda l: "radiobox-whatsapp.pairing" in l and "rm -f" not in l,
            "pairing flag create invocation",
        )
        self.assertLess(reset_failed_idx, flag_create_idx,
                        "reset-failed must run before the pairing flag is created")

    def test_creates_pairing_flag_before_restart_and_leaves_it_on_success(self):
        self._env["FAKE_QR_AT_POLL"] = "1"
        result = subprocess.run(
            ["bash", str(SCRIPT), "fake-target"],
            env=self._env,
            capture_output=True,
            text=True,
            timeout=20,
        )
        self.assertEqual(result.returncode, 0,
                         f"expected success; stderr={result.stderr!r}")
        log_lines = self._log_lines()
        flag_create_idx = self._first_index(
            log_lines,
            lambda l: "radiobox-whatsapp.pairing" in l and "rm -f" not in l,
            "pairing flag create invocation",
        )
        restart_idx = self._first_index(
            log_lines, lambda l: "systemctl restart" in l, "restart invocation"
        )
        self.assertLess(flag_create_idx, restart_idx,
                        "pairing override flag must be created before the restart")
        log = self._fake_log.read_text()
        self.assertNotRegex(
            log, r"rm -f\s+\S*radiobox-whatsapp\.pairing",
            "pairing override flag must be LEFT IN PLACE on the success path "
            "(the human still needs to scan; the check script's own "
            "self-expiry bounds the window, not this script)",
        )

    def test_removes_pairing_flag_when_no_qr_appears(self):
        """exit-3 (no-QR) path removes the override flag -- nothing to scan,
        so no reason to leave the decline disabled."""
        self._env["FAKE_QR_AT_POLL"] = "never"
        self._env["WHATSAPP_QR_POLL_SECS"] = "6"
        result = subprocess.run(
            ["bash", str(SCRIPT), "fake-target"],
            env=self._env,
            capture_output=True,
            text=True,
            timeout=20,
        )
        self.assertEqual(result.returncode, 3,
                         f"expected exit 3; got {result.returncode}")
        log = self._fake_log.read_text()
        self.assertIn("radiobox-whatsapp.pairing", log)
        self.assertRegex(log, r"rm -f\s+\S*radiobox-whatsapp\.pairing",
                         "pairing override flag must be removed when no QR appears")

    def test_poll_budget_is_configurable_via_env_and_fast(self):
        """WHATSAPP_QR_POLL_SECS=6 makes the run finish well under 15 s."""
        self._env["FAKE_QR_AT_POLL"] = "never"
        self._env["WHATSAPP_QR_POLL_SECS"] = "6"
        before = time.monotonic()
        result = subprocess.run(
            ["bash", str(SCRIPT), "fake-target"],
            env=self._env,
            capture_output=True,
            text=True,
            timeout=20,
        )
        elapsed = time.monotonic() - before
        self.assertLess(elapsed, 15,
                        f"expected <15 s wall-clock, got {elapsed:.1f}s; "
                        "script does not respect poll budget env var")
        self.assertEqual(result.returncode, 3,
                         f"expected exit 3; got {result.returncode}")


# ---------------------------------------------------------------------------
# Entry-point
# ---------------------------------------------------------------------------

if __name__ == "__main__":
    main()
