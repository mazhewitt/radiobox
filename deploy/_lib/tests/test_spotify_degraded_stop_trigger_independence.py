"""Run from repo root: python3 -m unittest deploy._lib.tests.test_spotify_degraded_stop_trigger_independence

Host half of spotify-degraded-stop "force-stop and reclaim are independent
triggers". The orchestrator half (which sentinel a degraded stop / a
DeviceNotFound play writes) is proven in
crates/radiobox-orchestrator/src/skills/spotify_degraded_stop_trigger_independence_tests.rs.

Here, with both host triggers installed:
- each .path watcher fires on its own sentinel and nothing else, and starts
  its own oneshot, so the force-stop sentinel can never start the reclaim
  oneshot (and the reverse);
- the orchestrator's default sentinel paths are the files those watchers see;
- the force-stop oneshot is restart-only (run for real, with systemctl, podman
  and install replaced by exported bash functions that record what happens),
  while the reclaim oneshot restores credentials and then restarts.
"""

from __future__ import annotations

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
TEMPLATES = REPO_ROOT / "deploy/ansible/roles/quadlet_install/templates"
FILES = REPO_ROOT / "deploy/ansible/roles/env_rendering/files"
CONFIG_RS = REPO_ROOT / "crates/radiobox-orchestrator/src/config.rs"
ORCH_ENV = REPO_ROOT / "deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2"

SENTINEL_DIR = "/var/lib/radiobox/reclaim"
FORCESTOP_SENTINEL = f"{SENTINEL_DIR}/forcestop.request"
RECLAIM_SENTINEL = f"{SENTINEL_DIR}/reclaim.request"

TRIGGERS = {
    "forcestop": FORCESTOP_SENTINEL,
    "reclaim": RECLAIM_SENTINEL,
}

# Every systemd [Path] directive that makes a .path unit fire.
WATCH_KEYS = (
    "PathExists",
    "PathExistsGlob",
    "PathChanged",
    "PathModified",
    "DirectoryNotEmpty",
)

FOREIGN = '{"username":"hijacker"}'
KITCHEN = '{"username":"kitchen"}'

PRELUDE = r'''
podman() { echo "podman" >> "$EVENTS"; echo "$MOUNT"; }
install() {
  local src="${@: -2:1}" dst="${@: -1}"
  cp "$src" "$dst"
  echo "install" >> "$EVENTS"
}
systemctl() { echo "systemctl $*" >> "$EVENTS"; }
export -f podman install systemctl
'''


def unit_section(text: str, section: str) -> list[tuple[str, str]]:
    """The key=value lines of one [section] of a systemd unit."""
    entries: list[tuple[str, str]] = []
    current = None
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith(("#", ";")):
            continue
        if line.startswith("[") and line.endswith("]"):
            current = line[1:-1]
            continue
        if current == section and "=" in line:
            key, value = line.split("=", 1)
            entries.append((key.strip(), value.strip()))
    return entries


class TriggerIndependenceTests(unittest.TestCase):
    # spec: spotify-degraded-stop/force-stop-and-reclaim-are-independent-triggers
    def test_each_path_watcher_fires_only_on_its_own_sentinel(self):
        for name, sentinel in TRIGGERS.items():
            path_unit = (TEMPLATES / f"radiobox-librespot-{name}.path.j2").read_text()
            entries = unit_section(path_unit, "Path")
            watches = [(k, v) for k, v in entries if k in WATCH_KEYS]
            self.assertEqual(
                watches,
                [("PathExists", sentinel)],
                f"{name} .path must watch exactly its own sentinel",
            )
            units = [v for k, v in entries if k == "Unit"]
            self.assertEqual(
                units,
                [f"radiobox-librespot-{name}.service"],
                f"{name} .path must start only its own oneshot",
            )
        self.assertNotEqual(FORCESTOP_SENTINEL, RECLAIM_SENTINEL)

    # spec: spotify-degraded-stop/force-stop-and-reclaim-are-independent-triggers
    def test_each_oneshot_runs_its_own_script(self):
        for name in TRIGGERS:
            service = (TEMPLATES / f"radiobox-librespot-{name}.service.j2").read_text()
            exec_starts = [v for k, v in unit_section(service, "Service") if k == "ExecStart"]
            self.assertEqual(len(exec_starts), 1, f"{name} oneshot ExecStart")
            self.assertTrue(
                exec_starts[0].endswith(f"/radiobox-librespot-{name}.sh"),
                f"{name} oneshot must run its own script, got {exec_starts[0]!r}",
            )

    # spec: spotify-degraded-stop/force-stop-and-reclaim-are-independent-triggers
    def test_orchestrator_default_sentinels_are_the_watched_files(self):
        config = CONFIG_RS.read_text()
        self.assertIn(
            'std::env::var("RADIOBOX_FORCESTOP_SENTINEL_PATH")', config
        )
        self.assertIn(f'PathBuf::from("{FORCESTOP_SENTINEL}")', config)
        self.assertIn(f'PathBuf::from("{RECLAIM_SENTINEL}")', config)
        self.assertIn(
            f"RADIOBOX_RECLAIM_SENTINEL_PATH={{{{ radiobox_reclaim_sentinel_path"
            f" | default('{RECLAIM_SENTINEL}') }}}}",
            ORCH_ENV.read_text(),
        )

    def _run(self, name: str):
        tmp = Path(tempfile.mkdtemp())
        root = tmp / "radiobox"
        (root / "reclaim").mkdir(parents=True)
        (root / "spotify").mkdir(parents=True)
        (root / "spotify/librespot-kitchen-credentials.json").write_text(KITCHEN)
        mount = tmp / "volume"
        mount.mkdir()
        (mount / "credentials.json").write_text(FOREIGN)
        sentinel = root / "reclaim" / f"{name}.request"
        sentinel.write_text("")
        script = tmp / f"{name}.sh"
        script.write_text(
            (FILES / f"radiobox-librespot-{name}.sh")
            .read_text()
            .replace("/var/lib/radiobox", str(root))
        )
        events = tmp / "events"
        events.touch()
        env = dict(os.environ, MOUNT=str(mount), EVENTS=str(events))
        proc = subprocess.run(
            ["bash", "-c", PRELUDE + f'bash "{script}"'],
            env=env, capture_output=True, text=True, timeout=30,
        )
        return (
            proc,
            events.read_text().splitlines(),
            (mount / "credentials.json").read_text(),
            sentinel.exists(),
        )

    # spec: spotify-degraded-stop/force-stop-and-reclaim-are-independent-triggers
    def test_forcestop_oneshot_only_restarts_librespot(self):
        proc, events, credentials, sentinel_left = self._run("forcestop")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(events, ["systemctl restart radiobox-librespot.service"])
        self.assertEqual(credentials, FOREIGN, "force-stop must not touch the cache")
        self.assertFalse(sentinel_left, "force-stop consumes its sentinel")

    # spec: spotify-degraded-stop/force-stop-and-reclaim-are-independent-triggers
    def test_reclaim_oneshot_restores_credentials_then_restarts(self):
        proc, events, credentials, sentinel_left = self._run("reclaim")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(
            events,
            ["podman", "install", "systemctl restart radiobox-librespot.service"],
        )
        self.assertEqual(credentials, KITCHEN)
        self.assertFalse(sentinel_left, "reclaim consumes its sentinel")


if __name__ == "__main__":
    unittest.main()
