"""Run from repo root: python3 -m unittest deploy._lib.tests.test_tts_packaging_null_audio_out_without_alsa

tts-packaging: on a guest with no /dev/snd/controlC0 and PipeWire off, the
canonical deployment automation (env_rendering role) writes
/etc/radiobox/piper.env with RADIOBOX_TTS_AUDIO_OUT=null.

No playbook is run and jinja2 is not a dependency (deploy/TESTING.md): the
role's own `_radiobox_audio_out` set_fact expression is lifted from
tasks/main.yml and evaluated with the stat result the role registers, and
the piper.env.j2 line that carries it is substituted by hand. The synthesis
half of the scenario (null mode still synthesises) is proven by
tts/tests/tts_packaging_null_mode_synthesises_silently.rs.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path
from types import SimpleNamespace

REPO_ROOT = Path(__file__).resolve().parents[3]
ROLE = REPO_ROOT / "deploy/ansible/roles/env_rendering"
ALL_VARS = REPO_ROOT / "deploy/ansible/inventory/group_vars/all.yml"


def _task_block(tasks: str, name: str) -> str:
    start = tasks.index(f"- name: {name}")
    nxt = tasks.find("\n- name:", start + 1)
    return tasks[start:] if nxt == -1 else tasks[start:nxt]


def _audio_out(pipewire_enabled: bool, control_c0_exists: bool) -> str:
    """Evaluate the role's set_fact expression for the given host facts."""
    tasks = (ROLE / "tasks/main.yml").read_text()
    stat = _task_block(tasks, "Detect audio backend for rendered service envs")
    path = re.search(r"path:\s*(\S+)", stat).group(1)
    register = re.search(r"register:\s*(\S+)", stat).group(1)
    fact = _task_block(tasks, "Set rendered audio output mode")
    expr = re.search(r"_radiobox_audio_out:\s*>-\s*\{\{(.*?)\}\}", fact, re.S).group(1)
    # The only filters in the expression; both are identity on a Python bool.
    py = " ".join(expr.split()).replace("| default(false) | bool", "")
    self_check = re.sub(r"[\s()]", "", py)
    assert "|" not in self_check, f"unhandled jinja filter in {expr!r}"
    facts = {
        "pipewire_enabled": pipewire_enabled,
        register: SimpleNamespace(
            stat=SimpleNamespace(exists=control_c0_exists and path == "/dev/snd/controlC0")
        ),
    }
    return eval(py, {"__builtins__": {}}, facts)  # noqa: S307 - repo-owned expr


def _rendered_piper_env(audio_out: str) -> tuple[str, str]:
    """(destination path, RADIOBOX_TTS_AUDIO_OUT line) as the role renders them."""
    tasks = (ROLE / "tasks/main.yml").read_text()
    render = _task_block(tasks, "Render Piper env file")
    src = re.search(r"src:\s*(\S+)", render).group(1)
    dest = re.search(r'dest:\s*"([^"]+)"', render).group(1)
    env_dir = re.search(r'^radiobox_env_dir:\s*"(\S+)"', ALL_VARS.read_text(), re.M).group(1)
    dest = dest.replace("{{ radiobox_env_dir }}", env_dir)
    template = (ROLE / "templates" / src).read_text()
    line = next(l for l in template.splitlines() if l.startswith("RADIOBOX_TTS_AUDIO_OUT="))
    return dest, re.sub(r"\{\{\s*_radiobox_audio_out\s*\}\}", audio_out, line)


class NonAlsaGuestNullAudioOutTest(unittest.TestCase):
    # spec: tts-packaging/non-alsa-guest-configures-null-audio-output
    def test_guest_without_control_c0_and_pipewire_off_writes_null(self) -> None:
        mode = _audio_out(pipewire_enabled=False, control_c0_exists=False)
        dest, line = _rendered_piper_env(mode)
        self.assertEqual(dest, "/etc/radiobox/piper.env")
        self.assertEqual(line, "RADIOBOX_TTS_AUDIO_OUT=null")

    def test_the_same_host_with_control_c0_is_not_null(self) -> None:
        # Guards the evaluator: the null outcome must come from the missing
        # controlC0, not from an expression that always yields null.
        self.assertEqual(_audio_out(pipewire_enabled=False, control_c0_exists=True), "alsa")
        self.assertEqual(_audio_out(pipewire_enabled=True, control_c0_exists=False), "pipewire")


if __name__ == "__main__":
    unittest.main()
