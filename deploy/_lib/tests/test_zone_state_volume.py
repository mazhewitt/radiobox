"""Run from repo root: python3 -m unittest deploy._lib.tests.test_zone_state_volume

Guards the zone-state persistence mount (speaker-zones: "The active zone
persists across restarts").

`radiobox-zone-state.volume` is installed by quadlet_install, but a volume unit
only creates a podman volume — nothing persists unless a container mounts it.
Without the mount line below, `zone.ts` writes into the resolver's writable
layer and the selected zone is discarded by the per-start `podman rm -f`.

The `.volume` unit is only installed on pipewire_enabled hosts, so the mount
line must live inside the same `{% if pipewire_enabled %}` block — referencing
an uninstalled .volume unit would fail the resolver unit elsewhere.

Dependency-free text assertions, matching the other deploy tests.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]

RESOLVER_QUADLET = (
    REPO_ROOT
    / "deploy/ansible/roles/quadlet_install/templates/radiobox-resolver.container.j2"
)
ZONE_STATE_VOLUME = (
    REPO_ROOT
    / "deploy/ansible/roles/quadlet_install/templates/radiobox-zone-state.volume.j2"
)
ZONE_TS = REPO_ROOT / "resolver/src/zone.ts"

MOUNT_LINE = "Volume=radiobox-zone-state.volume:/data/zone-state"


class ZoneStateMountTests(unittest.TestCase):
    def setUp(self):
        self.quadlet = RESOLVER_QUADLET.read_text()

    def test_resolver_mounts_zone_state_volume(self):
        self.assertIn(MOUNT_LINE, self.quadlet)

    def test_mount_is_inside_the_pipewire_gate(self):
        # The .volume unit is installed only when pipewire_enabled.
        start = self.quadlet.index("{% if pipewire_enabled")
        end = self.quadlet.index("{% endif %}", start)
        idx = self.quadlet.index(MOUNT_LINE)
        self.assertLess(start, idx, "mount line is before the pipewire gate")
        self.assertLess(idx, end, "mount line is outside the pipewire gate")

    def test_mount_target_matches_zone_ts_default(self):
        # Pins the container-side path to the directory zone.ts actually writes.
        m = re.search(
            r"RADIOBOX_ZONE_STATE_PATH\s*\?\?\s*'([^']+)'", ZONE_TS.read_text()
        )
        self.assertIsNotNone(m, "zone.ts default state path not found")
        self.assertEqual(str(Path(m.group(1)).parent), "/data/zone-state")


class ZoneStateVolumeUnitTests(unittest.TestCase):
    def test_volume_unit_name_matches_the_mount_reference(self):
        volume = ZONE_STATE_VOLUME.read_text()
        self.assertRegex(volume, r"(?m)^VolumeName=radiobox-zone-state\s*$")


if __name__ == "__main__":
    unittest.main()
