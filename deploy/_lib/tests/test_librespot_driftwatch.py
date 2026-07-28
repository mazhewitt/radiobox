"""Run from repo root: python3 -m unittest deploy._lib.tests.test_librespot_driftwatch

librespot-drift-auto-recovery: coverage for the host-side drift watcher.

Behavioural: the matcher (`librespot-driftwatch.sh --check`, journal lines with
epoch-second first fields on stdin) must

- FIRE on the 2026-07-11 Loki capture of the wedged reconnect loop
  (re-`Authenticated` every ~6s co-occurring with dealer channel-closed),
- NOT fire on the healthy fresh-session/track-load portion of the same
  incident,
- NOT fire on days-long sparse reconnect churn (single re-auths hours apart —
  the pre-drift background noise that must not restart a working receiver).

Structural: the script/unit/env plumbing exists and is gated on
librespot_enabled like the other librespot trigger units.
"""

from __future__ import annotations

import subprocess
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]

DRIFTWATCH_SCRIPT = (
    REPO_ROOT / "deploy/ansible/roles/env_rendering/files/radiobox-librespot-driftwatch.sh"
)
DRIFTWATCH_SERVICE = (
    REPO_ROOT
    / "deploy/ansible/roles/quadlet_install/templates/radiobox-librespot-driftwatch.service.j2"
)
QUADLET_TASKS = REPO_ROOT / "deploy/ansible/roles/quadlet_install/tasks/main.yml"
ENV_RENDERING_TASKS = REPO_ROOT / "deploy/ansible/roles/env_rendering/tasks/main.yml"
FIXTURES = REPO_ROOT / "deploy/_lib/tests/fixtures/librespot"

# The tuned production defaults (also asserted present in the env template).
CHECK_ENV = {
    "DRIFTWATCH_REAUTH_THRESHOLD": "3",
    "DRIFTWATCH_WINDOW_SECS": "90",
}


def run_check(fixture: Path) -> subprocess.CompletedProcess:
    return subprocess.run(
        ["bash", str(DRIFTWATCH_SCRIPT), "--check"],
        stdin=fixture.open("rb"),
        capture_output=True,
        text=True,
        env={"PATH": "/usr/bin:/bin", **CHECK_ENV},
        timeout=30,
    )


class DriftwatchMatcherTests(unittest.TestCase):
    def test_fires_on_the_2026_07_11_reconnect_loop_capture(self):
        result = run_check(FIXTURES / "drift-reconnect-loop.log")
        self.assertEqual(
            result.returncode,
            0,
            f"matcher must fire on the wedged reconnect loop; "
            f"stdout={result.stdout!r} stderr={result.stderr!r}",
        )
        self.assertIn("drift signature", result.stdout)

    def test_does_not_fire_on_healthy_track_load(self):
        result = run_check(FIXTURES / "healthy-track-load.log")
        self.assertNotEqual(
            result.returncode,
            0,
            f"matcher must NOT fire on a healthy fresh session; "
            f"stdout={result.stdout!r}",
        )

    def test_does_not_fire_at_the_reauth_threshold_minus_one(self):
        # Wedge portion truncated to two in-window re-auths (the third is cut):
        # below N=3, even with dealer noise present.
        result = run_check(FIXTURES / "two-reauths-below-threshold.log")
        self.assertNotEqual(
            result.returncode,
            0,
            f"matcher must NOT fire below the re-auth threshold; "
            f"stdout={result.stdout!r}",
        )

    def test_does_not_fire_without_dealer_channel_closed(self):
        # Same re-auth cadence but every dealer channel-closed line removed
        # (clean reconnects, e.g. a flaky AP): both halves of the signature
        # are required.
        result = run_check(FIXTURES / "reauth-loop-no-dealer.log")
        self.assertNotEqual(
            result.returncode,
            0,
            f"matcher must NOT fire without the dealer channel-closed half; "
            f"stdout={result.stdout!r}",
        )

    def test_does_not_fire_on_sparse_reconnect_churn(self):
        result = run_check(FIXTURES / "sparse-reconnects.log")
        self.assertNotEqual(
            result.returncode,
            0,
            f"matcher must NOT fire on hours-apart reconnects; "
            f"stdout={result.stdout!r}",
        )

    def test_fires_on_the_2026_07_28_key_starvation_capture(self):
        # Second field presentation of the same wedge (captured live on the Pi
        # 2026-07-28): the session drops mid-load ("Spirc shut down
        # unexpectedly" / "Broken pipe") and the audio-key request issued on the
        # dead channel times out, so the track decodes to nothing
        # ("end of stream") and playback is silently broken. Only ONE re-auth
        # per play attempt, so the re-auth-loop half of the signature never
        # reaches its threshold and the watcher stayed silent through two
        # failed user turns.
        result = run_check(FIXTURES / "drift-key-starvation.log")
        self.assertEqual(
            result.returncode,
            0,
            f"matcher must fire on the key-starvation wedge; "
            f"stdout={result.stdout!r} stderr={result.stderr!r}",
        )
        self.assertIn("drift signature", result.stdout)

    def test_does_not_fire_on_an_unplayable_track_skip(self):
        # A single track that cannot be loaded (region lock, bad master) also
        # ends in "end of stream" + "Skipping to next track", but WITHOUT a
        # session drop or a key timeout — the receiver is healthy and moves on
        # to the next track. Restarting here would interrupt working playback.
        result = run_check(FIXTURES / "unavailable-track-skip.log")
        self.assertNotEqual(
            result.returncode,
            0,
            f"matcher must NOT fire on a lone unplayable track; "
            f"stdout={result.stdout!r}",
        )


class DriftwatchStructureTests(unittest.TestCase):
    def test_artifacts_exist(self):
        for p in (DRIFTWATCH_SCRIPT, DRIFTWATCH_SERVICE):
            self.assertTrue(p.exists(), f"missing driftwatch artifact: {p}")

    def test_script_restarts_with_cooldown_guard(self):
        script = DRIFTWATCH_SCRIPT.read_text()
        self.assertIn("systemctl restart radiobox-librespot.service", script)
        self.assertIn("DRIFTWATCH_COOLDOWN_SECS", script)
        # Restart-only: never touches credentials (that is reclaim's job).
        for forbidden in ("credentials.json", "librespot-kitchen-credentials"):
            self.assertNotIn(forbidden, script)

    def test_unit_is_installed_and_gated_on_librespot_enabled(self):
        tasks = QUADLET_TASKS.read_text()
        for marker in (
            "Install librespot driftwatch service",
            "Enable + start librespot driftwatch service",
            "Stop + disable librespot driftwatch service when disabled",
            "Remove librespot driftwatch unit when disabled",
        ):
            self.assertIn(marker, tasks, f"missing quadlet task: {marker!r}")
        self.assertIn("/etc/systemd/system/radiobox-librespot-driftwatch.service", tasks)

    def test_env_rendering_installs_script_and_env_file(self):
        tasks = ENV_RENDERING_TASKS.read_text()
        self.assertIn("install librespot driftwatch script", tasks)
        self.assertIn("render librespot driftwatch env", tasks)


if __name__ == "__main__":
    unittest.main()
