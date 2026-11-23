"""Run from repo root: python3 -m unittest deploy._lib.tests.test_librespot_restart_stamp_after_restart

Behavioural proof for spotify-connect-drift-recovery: each host trigger oneshot
(force-stop and reclaim) that restarts radiobox-librespot writes the shared
completion stamp only once `systemctl restart` has returned, carrying a
timestamp later than the orchestrator's signal. The real scripts run with
their /var/lib/radiobox paths rewritten into a temp dir, and with `date`,
systemctl, podman and install replaced by exported bash functions. `date`
reads a fake clock; the systemctl stub records whether a stamp existed while
the restart ran and advances the clock, as a restart that takes time would.
"""

from __future__ import annotations

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
FILES = REPO_ROOT / "deploy/ansible/roles/env_rendering/files"

SIGNAL_TIME = 1_700_000_000
STALE_STAMP = SIGNAL_TIME - 3600
RESTART_SECS = 5

PRELUDE = r'''
date() { cat "$CLOCK"; }
podman() { echo "$MOUNT"; }
install() { local src="${@: -2:1}" dst="${@: -1}"; cp "$src" "$dst"; }
systemctl() {
  echo "restart:$*:stamp=$(cat "$STAMP" 2>/dev/null || echo none)" >> "$EVENTS"
  echo $(( $(cat "$CLOCK") + RESTART_SECS )) > "$CLOCK"
}
export -f date podman install systemctl
'''


class RestartStampWrittenAfterRestartTests(unittest.TestCase):
    def _run(self, script_name: str, sentinel: str):
        tmp = Path(tempfile.mkdtemp())
        root = tmp / "radiobox"
        (root / "reclaim").mkdir(parents=True)
        (root / "spotify").mkdir(parents=True)
        (root / "spotify/librespot-kitchen-credentials.json").write_text("{}")
        mount = tmp / "volume"
        mount.mkdir()
        stamp = root / "reclaim/librespot-restart.stamp"
        # An earlier restart left a stale stamp; the orchestrator then signals.
        stamp.write_text(f"{STALE_STAMP}\n")
        (root / f"reclaim/{sentinel}").write_text("")
        clock = tmp / "clock"
        clock.write_text(f"{SIGNAL_TIME}\n")
        events = tmp / "events"
        events.touch()
        script = tmp / script_name
        script.write_text(
            (FILES / script_name).read_text().replace("/var/lib/radiobox", str(root))
        )
        env = dict(
            os.environ,
            CLOCK=str(clock),
            MOUNT=str(mount),
            EVENTS=str(events),
            STAMP=str(stamp),
            RESTART_SECS=str(RESTART_SECS),
        )
        proc = subprocess.run(
            ["bash", "-c", PRELUDE + f'bash "{script}"'],
            env=env, capture_output=True, text=True, timeout=30,
        )
        return proc, events.read_text().splitlines(), stamp

    def _assert_stamp_after_restart(self, script_name: str, sentinel: str):
        proc, events, stamp = self._run(script_name, sentinel)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        # The trigger unit restarted librespot exactly once; while the restart
        # ran, only the stale stamp was there (no early completion stamp).
        self.assertEqual(
            events,
            [f"restart:restart radiobox-librespot.service:stamp={STALE_STAMP}"],
        )
        # Once the restart finished, the stamp carries the current time,
        # which is later than the orchestrator's signal time.
        written = int(stamp.read_text().strip())
        self.assertEqual(written, SIGNAL_TIME + RESTART_SECS)
        self.assertGreater(written, SIGNAL_TIME)

    # spec: spotify-connect-drift-recovery/stamp-is-written-after-the-restart-completes
    def test_forcestop_writes_completion_stamp_after_restart(self):
        self._assert_stamp_after_restart(
            "radiobox-librespot-forcestop.sh", "forcestop.request"
        )

    # spec: spotify-connect-drift-recovery/stamp-is-written-after-the-restart-completes
    def test_reclaim_writes_completion_stamp_after_restart(self):
        self._assert_stamp_after_restart(
            "radiobox-librespot-reclaim.sh", "reclaim.request"
        )


if __name__ == "__main__":
    unittest.main()
