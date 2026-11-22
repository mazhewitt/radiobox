"""Run from repo root: python3 -m unittest deploy._lib.tests.test_reclaim_script_restores_blob

Behavioural proof for spotify-speaker-reclaim: the host reclaim oneshot must put
the kitchen credential blob over a takeover-overwritten credentials.json BEFORE
it restarts librespot. The real script is run with its /var/lib/radiobox paths
rewritten into a temp dir (a copy; the shipped script is untouched) and with
podman / systemctl / install replaced by exported bash functions that record
what librespot would load at the instant of the restart.
"""

from __future__ import annotations

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
SCRIPT = (
    REPO_ROOT / "deploy/ansible/roles/env_rendering/files/radiobox-librespot-reclaim.sh"
)

FOREIGN = '{"username":"hijacker"}'
KITCHEN = '{"username":"kitchen"}'

PRELUDE = r'''
podman() { echo "$MOUNT"; }
install() {
  # install -o root -g root -m 600 SRC DST  (chown needs root; copy instead)
  local src="${@: -2:1}" dst="${@: -1}"
  cp "$src" "$dst"
  echo "install" >> "$EVENTS"
}
systemctl() {
  echo "restart-saw:$(cat "$MOUNT/credentials.json")" >> "$EVENTS"
}
export -f podman install systemctl
'''


class ReclaimScriptRestoresBlobTests(unittest.TestCase):
    def _run(self, *, with_blob: bool):
        tmp = Path(tempfile.mkdtemp())
        root = tmp / "radiobox"
        (root / "reclaim").mkdir(parents=True)
        (root / "spotify").mkdir(parents=True)
        mount = tmp / "volume"
        mount.mkdir()
        (mount / "credentials.json").write_text(FOREIGN)
        if with_blob:
            (root / "spotify/librespot-kitchen-credentials.json").write_text(KITCHEN)
        (root / "reclaim/reclaim.request").write_text("")
        script = tmp / "reclaim.sh"
        script.write_text(SCRIPT.read_text().replace("/var/lib/radiobox", str(root)))
        events = tmp / "events"
        events.touch()
        env = dict(os.environ, MOUNT=str(mount), EVENTS=str(events))
        proc = subprocess.run(
            ["bash", "-c", PRELUDE + f'bash "{script}"'],
            env=env, capture_output=True, text=True, timeout=30,
        )
        return proc, events.read_text().splitlines(), (mount / "credentials.json").read_text()

    # spec: spotify-speaker-reclaim/bare-restart-alone-does-not-reclaim-after-a-takeover
    def test_kitchen_blob_overwrites_foreign_credentials_before_restart(self):
        proc, events, final = self._run(with_blob=True)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        # blob restored first, then restart; librespot would load the kitchen account
        self.assertEqual(events, ["install", f"restart-saw:{KITCHEN}"])
        self.assertNotIn("hijacker", "".join(events))
        self.assertEqual(final, KITCHEN)

    def test_missing_blob_refuses_rather_than_bare_restart(self):
        proc, events, final = self._run(with_blob=False)
        self.assertNotEqual(proc.returncode, 0)
        self.assertEqual(events, [])  # no restart that would reconnect as foreign
        self.assertEqual(final, FOREIGN)


if __name__ == "__main__":
    unittest.main()
