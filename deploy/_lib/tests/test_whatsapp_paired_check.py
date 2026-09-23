"""Run from repo root: python3 -m unittest deploy._lib.tests.test_whatsapp_paired_check
via: python3 -m unittest discover -s deploy/_lib/tests -t .

radiobox-whatsapp-paired-check.sh: the ExecCondition= gate for
radiobox-whatsapp.service (.scratch/whatsapp-bridge-stability/01, decided
2026-07-21). Restart=always is right for a PAIRED bridge (self-heal a
recoverable drop) but wrong for an UNPAIRED one -- a logged-out session can't
be healed by restarting, and Restart=always just churns fresh QR-pairing
handshakes forever (measured: 85 pointless handshakes/48h). This script reads
the whatsmeow store (via a transient `podman run` against the named volume,
since the container may not be running -- that's exactly what's being
decided) and permits a normal (re)start only when it has >=1 device row.

Exercised through a faked `podman` on PATH -- no real store/container touched.
"""

from __future__ import annotations

import os
import subprocess
import tempfile
import time
from pathlib import Path
from unittest import TestCase, main

REPO_ROOT = Path(__file__).resolve().parents[3]
SCRIPT = (
    REPO_ROOT
    / "deploy/ansible/roles/env_rendering/files/radiobox-whatsapp-paired-check.sh"
)

_FAKE_PODMAN = r"""#!/usr/bin/env bash
LOG="${FAKE_LOG:-/dev/null}"
printf 'podman %s\n' "$*" >> "$LOG"
if [[ "${FAKE_PODMAN_MODE:-count}" == "fail" ]]; then
    echo "error probing store" >&2
    exit 1
fi
printf '%s\n' "${FAKE_DEVICE_COUNT:-0}"
exit 0
"""


class WhatsAppPairedCheckTests(TestCase):
    """Behavioural tests for radiobox-whatsapp-paired-check.sh."""

    def setUp(self) -> None:
        self._tmpdir = tempfile.TemporaryDirectory()
        self._bin = Path(self._tmpdir.name) / "bin"
        self._bin.mkdir()
        fake_podman = self._bin / "podman"
        fake_podman.write_text(_FAKE_PODMAN)
        fake_podman.chmod(0o755)
        self._fake_log = Path(self._tmpdir.name) / "fake.log"
        self._fake_log.touch()
        self._flag = Path(self._tmpdir.name) / "pairing-flag"
        self._sentinel = Path(self._tmpdir.name) / "whatsapp-state" / "unpaired"
        self._env = {
            "WHATSAPP_UNPAIRED_SENTINEL": str(self._sentinel),
            "PATH": f"{self._bin}:/usr/bin:/bin",
            "FAKE_LOG": str(self._fake_log),
            "WHATSAPP_PAIRING_FLAG": str(self._flag),
        }

    def tearDown(self) -> None:
        self._tmpdir.cleanup()

    def _run(self, image="localhost/radiobox-whatsapp:test"):
        args = ["bash", str(SCRIPT)]
        if image is not None:
            args.append(image)
        return subprocess.run(
            args, env=self._env, capture_output=True, text=True, timeout=20
        )

    def test_permits_when_device_count_is_positive(self):
        self._env["FAKE_DEVICE_COUNT"] = "1"
        result = self._run()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("permitting", result.stderr)

    def test_declines_when_device_count_is_zero(self):
        self._env["FAKE_DEVICE_COUNT"] = "0"
        result = self._run()
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("declining", result.stderr)

    def test_permits_without_invoking_podman_when_pairing_flag_is_fresh(self):
        self._flag.write_text("")
        self._env["FAKE_DEVICE_COUNT"] = "0"  # would decline if actually consulted
        result = self._run()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self._fake_log.read_text(),
            "",
            "podman must not be invoked when the pairing override flag is fresh",
        )
        self.assertTrue(self._flag.exists(),
                        "a fresh pairing flag must be left in place, not deleted")

    def test_stale_pairing_flag_is_deleted_and_store_check_proceeds(self):
        """A flag older than the ~15-min self-expiry window must be deleted
        and ignored -- the check falls through to the normal store probe
        instead of permitting on the stale override (whatsapp-pair.sh
        deliberately leaves the flag in place on its success path, relying
        on this self-expiry to bound the override window rather than
        removing it itself)."""
        self._flag.write_text("")
        stale_mtime = time.time() - (16 * 60)
        os.utime(self._flag, (stale_mtime, stale_mtime))
        self._env["FAKE_DEVICE_COUNT"] = "1"
        result = self._run()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("permitting", result.stderr)
        log = self._fake_log.read_text()
        self.assertNotEqual(
            log, "", "a stale pairing flag must fall through to the store probe"
        )
        self.assertFalse(self._flag.exists(),
                         "a stale pairing flag must be deleted, not left dangling")

    def test_stale_pairing_flag_deleted_then_declines_on_zero_devices(self):
        self._flag.write_text("")
        stale_mtime = time.time() - (16 * 60)
        os.utime(self._flag, (stale_mtime, stale_mtime))
        self._env["FAKE_DEVICE_COUNT"] = "0"
        result = self._run()
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("declining", result.stderr)
        self.assertFalse(self._flag.exists(),
                         "a stale pairing flag must be deleted even on the decline path")

    def test_permits_fail_safe_when_podman_probe_errors(self):
        self._env["FAKE_PODMAN_MODE"] = "fail"
        result = self._run()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("permitting", result.stderr)

    def test_permits_fail_safe_when_no_image_arg_given(self):
        result = self._run(image=None)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self._fake_log.read_text(),
            "",
            "podman must not be invoked with no image ref given",
        )

    def test_declines_and_logs_zero_devices_message(self):
        self._env["FAKE_DEVICE_COUNT"] = "0"
        result = self._run()
        self.assertIn("0 device", result.stderr.lower())

    def test_permits_and_logs_device_count(self):
        self._env["FAKE_DEVICE_COUNT"] = "2"
        result = self._run()
        self.assertIn("2 device", result.stderr.lower())

    def test_podman_invocation_overrides_entrypoint_to_sqlite3(self):
        """The bridge image's ENTRYPOINT is the whatsapp-bridge binary
        (deploy/whatsapp/Containerfile), so `podman run <image> sqlite3 ...`
        with no --entrypoint override passes "sqlite3 ..." as ARGV to the
        bridge binary, not as a shell command -- sqlite3 never runs. The
        invocation must explicitly override the entrypoint."""
        self._env["FAKE_DEVICE_COUNT"] = "1"
        result = self._run(image="localhost/radiobox-whatsapp:test")
        self.assertEqual(result.returncode, 0, result.stderr)
        log = self._fake_log.read_text()
        self.assertIn("--entrypoint sqlite3", log,
                      f"podman run must override the entrypoint to sqlite3; log={log!r}")

    def test_podman_invocation_mounts_the_store_volume_and_queries_whatsmeow_device(self):
        self._env["FAKE_DEVICE_COUNT"] = "1"
        result = self._run(image="localhost/radiobox-whatsapp:test")
        self.assertEqual(result.returncode, 0, result.stderr)
        log = self._fake_log.read_text()
        self.assertIn("-v radiobox-whatsapp-data:/store", log,
                      f"podman run must mount the named store volume; log={log!r}")
        self.assertIn("localhost/radiobox-whatsapp:test", log,
                      f"podman run must reference the image ref argument; log={log!r}")
        self.assertIn("/store/whatsapp.db", log,
                      f"podman run must point sqlite3 at the whatsmeow auth db; log={log!r}")
        self.assertIn("whatsmeow_device", log,
                      f"podman run must query the whatsmeow_device table; log={log!r}")

    # --- unpaired sentinel (.scratch/whatsapp-bridge-stability/03) ---------
    # The orchestrator reads this host file to choose "WhatsApp is logged out
    # and needs re-pairing" over the generic can't-reach reply. Only a
    # CONFIRMED device count may change it; unknown states leave it alone.

    def _preseed_sentinel(self):
        self._sentinel.parent.mkdir(parents=True, exist_ok=True)
        self._sentinel.write_text("")

    def test_zero_devices_writes_unpaired_sentinel(self):
        self._env["FAKE_DEVICE_COUNT"] = "0"
        result = self._run()
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertTrue(self._sentinel.exists(),
                        "a confirmed 0-device store must write the unpaired sentinel")

    def test_positive_devices_removes_unpaired_sentinel(self):
        self._preseed_sentinel()
        self._env["FAKE_DEVICE_COUNT"] = "1"
        result = self._run()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(self._sentinel.exists(),
                         "a paired store must remove the unpaired sentinel")

    def test_probe_error_leaves_sentinel_untouched(self):
        self._env["FAKE_PODMAN_MODE"] = "fail"
        for preseeded in (False, True):
            with self.subTest(preseeded=preseeded):
                if preseeded:
                    self._preseed_sentinel()
                elif self._sentinel.exists():
                    self._sentinel.unlink()
                result = self._run()
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(self._sentinel.exists(), preseeded,
                                 "the fail-safe probe-error branch must not touch the sentinel")

    def test_no_image_arg_leaves_sentinel_untouched(self):
        for preseeded in (False, True):
            with self.subTest(preseeded=preseeded):
                if preseeded:
                    self._preseed_sentinel()
                result = self._run(image=None)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(self._sentinel.exists(), preseeded)

    def test_fresh_pairing_flag_clears_sentinel(self):
        """A fresh pairing flag means the operator is re-pairing right now
        (whatsapp-pair.sh installs it, then restarts the unit). After a
        successful scan the bridge stays up and nothing re-runs this check
        until the next unit start, possibly weeks later -- so this is the
        only point that can clear a stale sentinel. Leaving it would make
        every later transient bridge failure say "logged out"."""
        self._flag.write_text("")
        for preseeded in (False, True):
            with self.subTest(preseeded=preseeded):
                if preseeded:
                    self._preseed_sentinel()
                result = self._run()
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertFalse(self._sentinel.exists(),
                                 "a fresh pairing flag must clear the unpaired sentinel")
                self.assertEqual(self._fake_log.read_text(), "",
                                 "the pairing override must still not touch podman")

    def test_state_after_successful_repair_is_paired(self):
        """Unpaired (sentinel written) -> pair (fresh flag) -> the bridge is
        paired and up: no sentinel left for the orchestrator to misread."""
        self._env["FAKE_DEVICE_COUNT"] = "0"
        self.assertEqual(self._run().returncode, 1)
        self.assertTrue(self._sentinel.exists())
        self._flag.write_text("")  # whatsapp-pair.sh installs the flag, restarts
        self.assertEqual(self._run().returncode, 0)
        self.assertFalse(self._sentinel.exists(),
                         "after a re-pair start the unpaired sentinel must be gone")


if __name__ == "__main__":
    main()
