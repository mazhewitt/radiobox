"""Run from repo root: python3 -m unittest deploy._lib.tests.test_spotify_speaker_reclaim_host_trigger_chain

spotify-speaker-reclaim: the orchestrator only signals reclaim through the
shared sentinel; the host-side .path/.service pair does the credential restore
and the librespot restart. This walks the whole privilege-separated chain:

  orchestrator (reclaim.rs) writes the sentinel, never runs systemctl and never
  mounts the librespot cache volume
  -> radiobox-librespot-reclaim.path watches exactly that sentinel and starts
     radiobox-librespot-reclaim.service
  -> the service runs the installed host script
  -> the script restores the kitchen blob and restarts radiobox-librespot.

The sentinel write itself is proven by the orchestrator's
reclaim::tests::signal_writes_sentinel_then_cooldown_suppresses_rewrite.
Dependency-free (textual parse, stubbed commands) like the other deploy tests.
"""

from __future__ import annotations

import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
RECLAIM_RS = REPO_ROOT / "crates/radiobox-orchestrator/src/reclaim.rs"
TEMPLATES = REPO_ROOT / "deploy/ansible/roles/quadlet_install/templates"
ORCHESTRATOR_QUADLET = TEMPLATES / "radiobox-orchestrator.container.j2"
PATH_UNIT = TEMPLATES / "radiobox-librespot-reclaim.path.j2"
SERVICE_UNIT = TEMPLATES / "radiobox-librespot-reclaim.service.j2"
ENV_TASKS = REPO_ROOT / "deploy/ansible/roles/env_rendering/tasks/main.yml"
SCRIPT = (
    REPO_ROOT / "deploy/ansible/roles/env_rendering/files/radiobox-librespot-reclaim.sh"
)

SENTINEL = "/var/lib/radiobox/reclaim/reclaim.request"

PRELUDE = r'''
podman() { echo "$MOUNT"; }
install() {
  local src="${@: -2:1}" dst="${@: -1}"
  cp "$src" "$dst"
  echo "install:$dst" >> "$EVENTS"
}
systemctl() { echo "systemctl:$*" >> "$EVENTS"; }
export -f podman install systemctl
'''


def _code_without_comments(text: str) -> str:
    return "\n".join(
        line.split("//", 1)[0] for line in text.splitlines()
    )


def _unit_value(text: str, key: str) -> str:
    match = re.search(rf"^{key}=(.*)$", text, re.MULTILINE)
    assert match, f"{key}= not found"
    return match.group(1).strip()


class ReclaimHostTriggerChainTests(unittest.TestCase):
    # spec: spotify-speaker-reclaim/orchestrator-signals-reclaim-without-host-privilege
    def test_orchestrator_signals_via_sentinel_and_host_units_restore_and_restart(self):
        # THEN: the orchestrator signals through the shared sentinel ...
        code = _code_without_comments(RECLAIM_RS.read_text())
        self.assertIn(f'PathBuf::from("{SENTINEL}")', code)
        # ... rather than executing systemctl itself ...
        for forbidden in ("std::process", "Command::new", "\"systemctl", "tokio::process"):
            self.assertNotIn(forbidden, code)
        # ... or writing the cache volume (it is not even mounted in the container).
        quadlet = ORCHESTRATOR_QUADLET.read_text()
        self.assertIn(
            "Volume=/var/lib/radiobox/reclaim:/var/lib/radiobox/reclaim:Z", quadlet
        )
        self.assertNotIn("librespot-cache", quadlet)

        # AND: the host .path watches that sentinel and starts the host oneshot,
        path_unit = PATH_UNIT.read_text()
        self.assertEqual(_unit_value(path_unit, "PathExists"), SENTINEL)
        self.assertEqual(
            _unit_value(path_unit, "Unit"), "radiobox-librespot-reclaim.service"
        )
        # which runs the host reclaim script Ansible installs,
        service = SERVICE_UNIT.read_text()
        self.assertEqual(_unit_value(service, "Type"), "oneshot")
        exec_start = _unit_value(service, "ExecStart")
        self.assertEqual(
            exec_start, "{{ radiobox_env_dir }}/radiobox-librespot-reclaim.sh"
        )
        self.assertIn(
            'dest: "{{ radiobox_env_dir }}/radiobox-librespot-reclaim.sh"',
            ENV_TASKS.read_text(),
        )

        # and that script restores the credentials and restarts librespot.
        tmp = Path(tempfile.mkdtemp())
        root = tmp / "radiobox"
        (root / "reclaim").mkdir(parents=True)
        (root / "spotify").mkdir(parents=True)
        (root / "spotify/librespot-kitchen-credentials.json").write_text("kitchen")
        sentinel = root / "reclaim/reclaim.request"
        sentinel.write_text("1")
        mount = tmp / "volume"
        mount.mkdir()
        (mount / "credentials.json").write_text("foreign")
        script = tmp / "reclaim.sh"
        script.write_text(SCRIPT.read_text().replace("/var/lib/radiobox", str(root)))
        events = tmp / "events"
        events.touch()
        env = dict(os.environ, MOUNT=str(mount), EVENTS=str(events))
        proc = subprocess.run(
            ["bash", "-c", PRELUDE + f'bash "{script}"'],
            env=env, capture_output=True, text=True, timeout=30,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(
            events.read_text().splitlines(),
            [
                f"install:{mount}/credentials.json",
                "systemctl:restart radiobox-librespot.service",
            ],
        )
        self.assertEqual((mount / "credentials.json").read_text(), "kitchen")
        self.assertFalse(sentinel.exists(), "host oneshot must consume the sentinel")


if __name__ == "__main__":
    unittest.main()
