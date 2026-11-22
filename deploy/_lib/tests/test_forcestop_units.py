"""Run from repo root: python3 -m unittest deploy._lib.tests.test_forcestop_units

Structural guard for the stop-speaker-when-spotify-degraded host force-stop
trigger. Mirrors the reclaim units' shape but must stay DISTINCT from them:

- a separate .path watcher + RESTART-ONLY oneshot .service,
- watching a sentinel file (`forcestop.request`) that differs from the reclaim
  sentinel (`reclaim.request`) so the two triggers never cross-fire,
- reusing the (unconditionally-created) /var/lib/radiobox/reclaim directory so
  no second bind mount is needed,
- gated on librespot_enabled for install AND teardown,
- and emphatically NOT restoring any credential blob (that is reclaim's job).

Kept dependency-free (textual parse, no pyyaml) to match the other deploy tests
run via `python3 -m unittest discover`.
"""

from __future__ import annotations

import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]

QUADLET_TASKS = REPO_ROOT / "deploy/ansible/roles/quadlet_install/tasks/main.yml"
ENV_RENDERING_TASKS = REPO_ROOT / "deploy/ansible/roles/env_rendering/tasks/main.yml"
FORCESTOP_SCRIPT = (
    REPO_ROOT / "deploy/ansible/roles/env_rendering/files/radiobox-librespot-forcestop.sh"
)
FORCESTOP_SERVICE = (
    REPO_ROOT
    / "deploy/ansible/roles/quadlet_install/templates/radiobox-librespot-forcestop.service.j2"
)
FORCESTOP_PATH = (
    REPO_ROOT
    / "deploy/ansible/roles/quadlet_install/templates/radiobox-librespot-forcestop.path.j2"
)


class ForceStopUnitTests(unittest.TestCase):
    def test_unit_templates_exist(self):
        for p in (FORCESTOP_SCRIPT, FORCESTOP_SERVICE, FORCESTOP_PATH):
            self.assertTrue(p.exists(), f"missing force-stop artifact: {p}")

    # spec: spotify-degraded-stop/force-stop-does-not-touch-the-credential-cache
    def test_path_watches_distinct_sentinel_from_reclaim(self):
        path_unit = FORCESTOP_PATH.read_text()
        self.assertIn(
            "PathExists=/var/lib/radiobox/reclaim/forcestop.request",
            path_unit,
            "force-stop .path must watch the forcestop.request sentinel",
        )
        self.assertNotIn(
            "PathExists=/var/lib/radiobox/reclaim/reclaim.request",
            path_unit,
            "force-stop must NOT watch the reclaim sentinel (no cross-fire)",
        )
        self.assertIn(
            "Unit=radiobox-librespot-forcestop.service",
            path_unit,
        )

    # spec: spotify-degraded-stop/force-stop-does-not-touch-the-credential-cache
    def test_oneshot_restarts_only_and_never_restores_credentials(self):
        script = FORCESTOP_SCRIPT.read_text()
        self.assertIn("systemctl restart radiobox-librespot.service", script)
        # Restart-only: must not touch any credential blob or the cache volume.
        for forbidden in ("credentials.json", "librespot-kitchen-credentials", "podman volume inspect"):
            self.assertNotIn(
                forbidden,
                script,
                f"force-stop is restart-only; must not reference {forbidden!r}",
            )
        # Cooldown guard present.
        self.assertIn("forcestop.request", script)
        self.assertIn(".last-forcestop", script)

    def test_install_and_teardown_are_gated_on_librespot_enabled(self):
        tasks = QUADLET_TASKS.read_text()
        for marker in (
            "Install librespot force-stop oneshot service",
            "Install librespot force-stop path watcher",
            "Enable + start librespot force-stop path watcher",
            "Remove librespot force-stop units when disabled",
        ):
            self.assertIn(marker, tasks, f"missing quadlet task: {marker!r}")
        # Teardown removes both units.
        self.assertIn(
            "/etc/systemd/system/radiobox-librespot-forcestop.path", tasks
        )
        self.assertIn(
            "/etc/systemd/system/radiobox-librespot-forcestop.service", tasks
        )

    def test_both_oneshots_write_the_restart_completion_stamp(self):
        """librespot-drift-auto-recovery D2: after `systemctl restart` returns,
        each host trigger oneshot must touch the shared completion stamp so the
        orchestrator's re-registration probe can reject the dying pre-restart
        librespot (device listed, but restart not yet complete)."""
        reclaim_script = (
            REPO_ROOT
            / "deploy/ansible/roles/env_rendering/files/radiobox-librespot-reclaim.sh"
        )
        for script_path in (FORCESTOP_SCRIPT, reclaim_script):
            script = script_path.read_text()
            self.assertIn(
                'STAMP="/var/lib/radiobox/reclaim/librespot-restart.stamp"',
                script,
                f"{script_path.name} must define the shared restart-completion stamp",
            )
            # The write to the stamp must come AFTER the restart returns.
            restart_idx = script.index("systemctl restart radiobox-librespot.service")
            self.assertIn(
                '> "$STAMP"',
                script[restart_idx:],
                f"{script_path.name}: stamp write must follow the systemctl restart",
            )

    def test_env_rendering_installs_the_force_stop_script(self):
        tasks = ENV_RENDERING_TASKS.read_text()
        self.assertIn(
            "install host force-stop script",
            tasks,
            "env_rendering must install radiobox-librespot-forcestop.sh",
        )


if __name__ == "__main__":
    unittest.main()
