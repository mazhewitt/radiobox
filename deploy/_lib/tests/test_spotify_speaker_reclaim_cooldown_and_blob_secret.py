"""Run from repo root: python3 -m unittest deploy._lib.tests.test_spotify_speaker_reclaim_cooldown_and_blob_secret

spotify-speaker-reclaim:
- the host reclaim oneshot restarts librespot at most once per cooldown window
  and ignores (consumes) further signals until the window elapses. The real
  script is run with its /var/lib/radiobox paths rewritten into a temp dir and
  podman / systemctl / install replaced by exported bash functions;
- the kitchen credential blob is provisioned by Ansible to a root-owned 0600
  path from the SOPS-encrypted Pi inventory, never in plaintext.
"""

from __future__ import annotations

import os
import re
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
SCRIPT = (
    REPO_ROOT / "deploy/ansible/roles/env_rendering/files/radiobox-librespot-reclaim.sh"
)
TASKS = REPO_ROOT / "deploy/ansible/roles/env_rendering/tasks/main.yml"
GROUP_ALL = REPO_ROOT / "deploy/ansible/inventory/group_vars/all.yml"
PI_SOPS = REPO_ROOT / "deploy/ansible/inventory/group_vars/pi.sops.yml"

PRELUDE = r'''
podman() { echo "$MOUNT"; }
install() { local src="${@: -2:1}" dst="${@: -1}"; cp "$src" "$dst"; }
systemctl() { echo "restart" >> "$EVENTS"; }
export -f podman install systemctl
'''


class ReclaimCooldownTests(unittest.TestCase):
    def setUp(self):
        tmp = Path(tempfile.mkdtemp())
        self.root = tmp / "radiobox"
        (self.root / "reclaim").mkdir(parents=True)
        (self.root / "spotify").mkdir(parents=True)
        (self.root / "spotify/librespot-kitchen-credentials.json").write_text("{}")
        self.mount = tmp / "volume"
        self.mount.mkdir()
        self.script = tmp / "reclaim.sh"
        self.script.write_text(
            SCRIPT.read_text().replace("/var/lib/radiobox", str(self.root))
        )
        self.events = tmp / "events"
        self.events.touch()
        self.sentinel = self.root / "reclaim/reclaim.request"
        self.marker = self.root / "reclaim/.last-reclaim"

    def _signal(self):
        self.sentinel.write_text("")
        env = dict(os.environ, MOUNT=str(self.mount), EVENTS=str(self.events))
        proc = subprocess.run(
            ["bash", "-c", PRELUDE + f'bash "{self.script}"'],
            env=env, capture_output=True, text=True, timeout=60,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        return proc

    def _restarts(self):
        return self.events.read_text().splitlines().count("restart")

    # spec: spotify-speaker-reclaim/reclaim-cooldown-prevents-restart-storms
    def test_repeated_signals_within_cooldown_restart_once_until_it_elapses(self):
        for _ in range(3):
            self._signal()
            # every signal is consumed, so an ignored one cannot re-fire later
            self.assertFalse(self.sentinel.exists())
        self.assertEqual(self._restarts(), 1)

        # still inside the window: ignored
        self.marker.write_text(str(int(time.time()) - 10))
        proc = self._signal()
        self.assertIn("within cooldown", proc.stdout)
        self.assertEqual(self._restarts(), 1)

        # window elapsed: the next signal restarts again
        self.marker.write_text(str(int(time.time()) - 31))
        self._signal()
        self.assertEqual(self._restarts(), 2)


def _task_block(text: str, name_fragment: str) -> str:
    blocks = re.split(r"(?m)^(?=- name: )", text)
    matches = [b for b in blocks if name_fragment in b.splitlines()[0]]
    assert len(matches) == 1, f"expected one task matching {name_fragment!r}"
    return matches[0]


class KitchenBlobManagedSecretTests(unittest.TestCase):
    # spec: spotify-speaker-reclaim/kitchen-credential-blob-is-provisioned-as-a-managed-secret
    def test_blob_is_root_owned_0600_and_sourced_from_sops(self):
        block = _task_block(
            TASKS.read_text(), "provision kitchen librespot credentials from SOPS"
        )
        self.assertIn("ansible.builtin.copy:", block)
        self.assertIn(
            'dest: "{{ radiobox_lib_dir }}/spotify/librespot-kitchen-credentials.json"',
            block,
        )
        self.assertRegex(block, r'(?m)^\s+owner: root$')
        self.assertRegex(block, r'(?m)^\s+group: root$')
        self.assertRegex(block, r'(?m)^\s+mode: "0600"$')
        self.assertIn('content: "{{ librespot_kitchen_credentials }}"', block)
        self.assertRegex(block, r"(?m)^\s+no_log: true$")
        # the path the host reclaim script reads is the one provisioned
        self.assertRegex(GROUP_ALL.read_text(), r'(?m)^radiobox_lib_dir: "/var/lib/radiobox"$')
        self.assertIn(
            'BLOB="/var/lib/radiobox/spotify/librespot-kitchen-credentials.json"',
            SCRIPT.read_text(),
        )

        # the value lives only in the SOPS-encrypted inventory, encrypted
        sops = PI_SOPS.read_text()
        self.assertRegex(
            sops, r"(?m)^librespot_kitchen_credentials: ENC\[AES256_GCM,data:"
        )
        self.assertRegex(sops, r"(?m)^sops:$")
        for path in (REPO_ROOT / "deploy").rglob("*"):
            if not path.is_file() or path == PI_SOPS or "tests" in path.parts:
                continue
            if path.suffix not in {".yml", ".yaml", ".j2", ".json", ".env"}:
                continue
            for line in path.read_text(errors="ignore").splitlines():
                self.assertFalse(
                    re.match(r"\s*librespot_kitchen_credentials\s*:", line),
                    f"plaintext definition in {path}",
                )


if __name__ == "__main__":
    unittest.main()
