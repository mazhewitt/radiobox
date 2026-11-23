"""Run from repo root: python3 -m unittest deploy._lib.tests.test_speaker_zones_onkyo_host_from_config

speaker-zones: the living_room sink address comes from configuration.

The Onkyo's address lives in deployment config (`onkyo_host` in group_vars).
The radiobox-airplay Quadlet template turns it into RADIOBOX_ONKYO_HOST, and
the sidecar reads that variable at start-up. This test changes the configured
address, renders the template line the deploy writes, hands the rendered env to
the sidecar's own Config.from_env, and checks the sidecar targets the new
address, with no source file touched.

Dependency-free: jinja2 is not in this interpreter, so the single `{{ var }}`
substitution the deploy performs on these lines is done by hand.
"""

from __future__ import annotations

import os
import re
import sys
import unittest
from pathlib import Path
from unittest import mock


REPO_ROOT = Path(__file__).resolve().parents[3]
TEMPLATE = (
    REPO_ROOT
    / "deploy/ansible/roles/quadlet_install/templates/radiobox-airplay.container.j2"
)
GROUP_VARS = REPO_ROOT / "deploy/ansible/inventory/group_vars/all.yml"
SIDECAR_SRC = REPO_ROOT / "airplay/src"

NEW_ONKYO = "10.20.30.44"


def _render_environment(template: str, variables: dict) -> dict:
    """Render the template's Environment= lines and return them as a dict."""
    env = {}
    for line in template.splitlines():
        if not line.startswith("Environment="):
            continue

        def sub(match: re.Match) -> str:
            name = match.group(1)
            return str(variables.get(name, f"<unset:{name}>"))

        rendered = re.sub(r"\{\{\s*(\w+)\s*\}\}", sub, line[len("Environment="):])
        key, _, value = rendered.partition("=")
        env[key] = value
    return env


def _load_sidecar():
    sys.path.insert(0, str(SIDECAR_SRC))
    try:
        import airplay_sidecar  # noqa: PLC0415
    finally:
        sys.path.remove(str(SIDECAR_SRC))
    return airplay_sidecar


class LivingRoomSinkAddressFromConfigTests(unittest.TestCase):
    # spec: speaker-zones/living-room-sink-address-comes-from-configuration
    def test_changed_onkyo_host_in_config_retargets_airplay_sidecar(self):
        # The address is a deployment-config variable.
        self.assertRegex(GROUP_VARS.read_text(), r"(?m)^onkyo_host:\s*\S+")

        # WHEN the configured address changes and the deploy re-renders the unit.
        rendered = _render_environment(
            TEMPLATE.read_text(), {"onkyo_host": NEW_ONKYO}
        )
        self.assertEqual(rendered.get("RADIOBOX_ONKYO_HOST"), NEW_ONKYO)

        # THEN the sidecar, started with that environment, targets the new
        # address; AND no source file was edited to get there.
        sidecar_file = SIDECAR_SRC / "airplay_sidecar.py"
        before = sidecar_file.read_bytes()
        sidecar = _load_sidecar()
        with mock.patch.dict(
            os.environ, {"RADIOBOX_ONKYO_HOST": rendered["RADIOBOX_ONKYO_HOST"]}
        ):
            config = sidecar.Config.from_env()
        self.assertEqual(config.onkyo_host, NEW_ONKYO)
        self.assertNotIn(NEW_ONKYO, before.decode())
        self.assertEqual(sidecar_file.read_bytes(), before)


if __name__ == "__main__":
    unittest.main()
