"""Run from repo root: python3 -m unittest deploy._lib.tests.test_spotify_playback_librespot_initial_volume_pi

spotify-playback: librespot starts at volume 100 on the Pi.

The radiobox-librespot Quadlet passes `--initial-volume {{ librespot_initial_volume }}`
to librespot. group_vars/all.yml sets a default; host_vars/radiobox-pi.yml
overrides it for the kitchen Pi. Ansible gives host_vars precedence over
group_vars, so this test layers the two files in that order, renders the
template's Exec= command line, and checks librespot is invoked with
`--initial-volume 100` and that the 100 comes from the Pi host_vars.

Dependency-free: jinja2 is not in this interpreter, so the single `{{ var }}`
substitution and the `{% if %}` blocks are handled by hand (the Exec= line
carrying --initial-volume sits outside every conditional).
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
TEMPLATE = (
    REPO_ROOT
    / "deploy/ansible/roles/quadlet_install/templates/radiobox-librespot.container.j2"
)
GROUP_VARS = REPO_ROOT / "deploy/ansible/inventory/group_vars/all.yml"
PI_HOST_VARS = REPO_ROOT / "deploy/ansible/inventory/host_vars/radiobox-pi.yml"


def _scalar(yaml_text: str, name: str) -> str | None:
    match = re.search(
        rf"(?m)^{re.escape(name)}:\s*[\"']?([^\"'#\n]*?)[\"']?\s*(?:#.*)?$",
        yaml_text,
    )
    return match.group(1) if match else None


def _pi_vars(name: str) -> str | None:
    """Ansible precedence for one top-level scalar: host_vars over group_vars."""
    host = _scalar(PI_HOST_VARS.read_text(), name)
    return host if host is not None else _scalar(GROUP_VARS.read_text(), name)


def _exec_args(template: str, variables: dict) -> list[str]:
    """Render the Exec= continuation block into librespot's argument list."""
    lines = template.splitlines()
    start = next(i for i, line in enumerate(lines) if line.startswith("Exec="))
    collected = []
    for line in lines[start:]:
        if line.lstrip().startswith("{%"):
            continue
        collected.append(line)
        if not line.rstrip().endswith("\\"):
            break
    joined = " ".join(l.rstrip().rstrip("\\") for l in collected)[len("Exec="):]

    def sub(match: re.Match) -> str:
        name = match.group(1)
        return str(variables.get(name, f"<unset:{name}>"))

    return re.sub(r"\{\{\s*(\w+)\s*\}\}", sub, joined).split()


class LibrespotInitialVolumeOnPiTests(unittest.TestCase):
    # spec: spotify-playback/librespot-starts-at-volume-100-on-the-pi
    def test_pi_librespot_quadlet_invokes_initial_volume_100_from_host_vars(self):
        template = TEMPLATE.read_text()

        # AND the value rendered comes from the Pi host_vars file.
        pi_value = _scalar(PI_HOST_VARS.read_text(), "librespot_initial_volume")
        self.assertEqual(pi_value, "100")
        self.assertEqual(_pi_vars("librespot_initial_volume"), pi_value)

        # WHEN the container is started on the Pi (template rendered with the
        # Pi's layered variables).
        args = _exec_args(
            template, {"librespot_initial_volume": _pi_vars("librespot_initial_volume")}
        )

        # THEN librespot is invoked with --initial-volume 100.
        self.assertIn("--initial-volume", args)
        self.assertEqual(args[args.index("--initial-volume") + 1], "100")

        # The flag is driven by the variable, not a literal: rendering without
        # the Pi override yields the group default, not 100.
        group_default = _scalar(GROUP_VARS.read_text(), "librespot_initial_volume")
        self.assertNotEqual(group_default, "100")
        default_args = _exec_args(
            template, {"librespot_initial_volume": group_default}
        )
        self.assertEqual(
            default_args[default_args.index("--initial-volume") + 1], group_default
        )


if __name__ == "__main__":
    unittest.main()
