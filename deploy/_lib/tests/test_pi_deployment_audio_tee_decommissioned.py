"""Run from repo root: python3 -m unittest deploy._lib.tests.test_pi_deployment_audio_tee_decommissioned

pi-deployment: after `make deploy-pi` (bootstrap.yml with target=pi) the
audio-tee container is gone. quadlet_install stops the leftover service
and deletes its Quadlet (then reloads systemd, so the unit is not-found);
base_packages deletes both snd-aloop auto-load drop-ins, and nothing the
deploy ships creates them again or routes audio through a loopback card.

Dependency-free text assertions, matching the other deploy tests.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
ANSIBLE = REPO_ROOT / "deploy/ansible"
QUADLET_TASKS = ANSIBLE / "roles/quadlet_install/tasks/main.yml"
BASE_TASKS = ANSIBLE / "roles/base_packages/tasks/main.yml"

ALOOP_CONFS = ["/etc/modules-load.d/snd-aloop.conf", "/etc/modprobe.d/snd-aloop.conf"]


def _tasks(path: Path) -> list[str]:
    text = path.read_text()
    return [b for b in re.split(r"(?m)^(?=- name:)", text) if b.startswith("- name:")]


def _absent_paths(path: Path) -> dict[str, str]:
    """path -> task block, for every unconditional `state: absent` file task."""
    out = {}
    for block in _tasks(path):
        m = re.search(r"(?m)^\s+path: (.+)$", block)
        if m and "state: absent" in block and not re.search(r"(?m)^\s+when:", block):
            out[m.group(1).strip().strip('"')] = block
    return out


class AudioTeeContainerIsGone(unittest.TestCase):
    # spec: pi-deployment/audio-tee-container-is-gone
    def test_deploy_removes_audio_tee_unit_and_snd_aloop_autoload(self) -> None:
        roles = re.findall(r"(?m)^\s*- role: (\S+)", (ANSIBLE / "bootstrap.yml").read_text())
        self.assertIn("base_packages", roles)
        self.assertIn("quadlet_install", roles)

        # The unit: stopped, its Quadlet removed, systemd reloaded.
        removed = _absent_paths(QUADLET_TASKS)
        quadlet = "{{ quadlet_dest_dir }}/radiobox-audio-tee.container"
        self.assertIn(quadlet, removed)
        self.assertIn("reload systemd", removed[quadlet])
        stops = [b for b in _tasks(QUADLET_TASKS) if "systemctl stop radiobox-audio-tee.service" in b]
        self.assertEqual(len(stops), 1)
        self.assertNotRegex(stops[0], r"(?m)^\s+when:")

        # No snd-aloop auto-load configuration remains.
        removed_base = _absent_paths(BASE_TASKS)
        for conf in ALOOP_CONFS:
            self.assertIn(conf, removed_base)

        # Nothing the deploy ships recreates the unit or routes audio through
        # a loopback card.
        for f in (ANSIBLE / "roles").rglob("*"):
            if not f.is_file() or "verification" in f.parts:
                continue
            body = f.read_text(errors="replace")
            if f.name.endswith(".j2") or f.parent.name == "files":
                self.assertNotIn("audio-tee", f.name, str(f))
                self.assertNotRegex(body, r"snd[-_]aloop|hw:Loopback", str(f))
            for block in _tasks(f) if f.suffix == ".yml" else []:
                block = re.sub(r"(?m)^\s*#.*\n?", "", block)
                if re.search(r"snd-aloop|audio-tee", block):
                    self.assertTrue(
                        "state: absent" in block or "systemctl stop" in block
                        or "(decommissioned)" in block,
                        f"{f}: {block}",
                    )
                self.assertNotRegex(block, r"(?m)^\s+(name|modprobe): snd[-_]aloop", f"{f}: {block}")


if __name__ == "__main__":
    unittest.main()
