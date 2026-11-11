"""Run from repo root: python3 -m unittest deploy._lib.tests.test_satellite_defaults"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
TEMPLATE = REPO_ROOT / "deploy/ansible/roles/env_rendering/templates/wakeword.env.j2"
ALL_YML = REPO_ROOT / "deploy/ansible/inventory/group_vars/all.yml"

# Referenced by the template but deliberately NOT carried in group_vars/all.yml:
#  - _radiobox_audio_out: a set_fact computed by roles/env_rendering/tasks/main.yml
#  - wake_chime_device: must be set per host (voice-timers §6.4 assert)
NOT_IN_ALL_YML = {"_radiobox_audio_out", "wake_chime_device"}


def _top_level_scalars(path: Path) -> dict[str, str]:
    """Top-level `key: value` pairs of a YAML file, value unquoted.

    PyYAML is not available in this repo's python3, so this reads the flat
    key/scalar lines group_vars/all.yml uses; nested/list values come back
    as the raw text after the colon (only presence is checked for those).
    """
    out: dict[str, str] = {}
    for line in path.read_text().splitlines():
        m = re.match(r"^([A-Za-z_][A-Za-z0-9_]*):\s*(.*?)\s*$", line)
        if not m:
            continue
        raw = m.group(2)
        q = re.match(r"""^(["'])(.*?)\1(\s+#.*)?$""", raw)
        out[m.group(1)] = q.group(2) if q else re.sub(r"\s+#.*$", "", raw)
    return out


class WakewordDefaultTests(unittest.TestCase):
    def test_ansible_template_defaults_enable_wakeword(self):
        script = (
            REPO_ROOT
            / "deploy/ansible/roles/env_rendering/templates/wakeword.env.j2"
        ).read_text()
        self.assertIn("RADIOBOX_WAKE_ENABLED={{ wake_enabled }}\n", script)
        group = _top_level_scalars(ALL_YML)
        self.assertEqual(group.get("wake_enabled"), "true")

    def test_template_has_no_default_fallbacks(self):
        # group_vars is the single authority: a missing variable must fail
        # the render, not silently fall back to a template-local value.
        self.assertNotIn("| default(", TEMPLATE.read_text())

    def test_every_template_variable_is_defined_in_all_yml(self):
        text = TEMPLATE.read_text()
        names = set()
        for expr in re.findall(r"\{\{(.*?)\}\}", text):
            expr = re.sub(r"'[^']*'", "", expr)  # drop string literals
            names.update(re.findall(r"\b[A-Za-z_][A-Za-z0-9_]*\b", expr))
        names -= {"if", "else", "default"}
        group = _top_level_scalars(ALL_YML)
        missing = sorted(n for n in names - NOT_IN_ALL_YML if n not in group)
        self.assertEqual(missing, [])
        # The two fixture paths derive from fixture_dir.
        self.assertEqual(
            group["wake_fixture_path"], "{{ fixture_dir }}/wake-play-radio4.wav"
        )
        self.assertEqual(
            group["wake_stop_fixture_path"], "{{ fixture_dir }}/wake-stop.wav"
        )

    def test_ansible_template_contains_all_wakeword_keys(self):
        script = (
            REPO_ROOT
            / "deploy/ansible/roles/env_rendering/templates/wakeword.env.j2"
        ).read_text()
        for key in (
            "RADIOBOX_WAKE_MODEL=",
            "RADIOBOX_WAKE_CAPTURE_MS=",
            "RADIOBOX_WAKE_CAPTURE_DEVICE=",
            "RADIOBOX_WAKE_INPUT=",
            "RADIOBOX_WAKE_FIXTURE_PATH=",
            "RADIOBOX_WAKE_STOP_FIXTURE_PATH=",
            "RADIOBOX_ACK_DEVICE=",
            "RADIOBOX_WAKE_ENABLED=",
            "RADIOBOX_WAKE_CONFIDENCE=",
            "RADIOBOX_ACK_GRACE_MS=",
            "RADIOBOX_TICK_ENABLED=",
            "RADIOBOX_TICK_VOLUME_DB=",
            "RADIOBOX_WAKE_CLIPS_DIR=",
            "RADIOBOX_WAKE_CLIPS_URL=",
            "RADIOBOX_WAKE_CLIPS_MAX_MB=",
            "RADIOBOX_WAKE_CLIP_PREROLL_MS=",
        ):
            self.assertIn(key, script)


class WakeKnobCodeDefaultsPinTests(unittest.TestCase):
    """Satellite no-Ansible code defaults must equal the tuned group_vars."""

    def _config(self):
        import importlib.util
        import sys

        spec = importlib.util.spec_from_file_location(
            "_satellite_config_pin", REPO_ROOT / "satellite/src/config.py"
        )
        mod = importlib.util.module_from_spec(spec)
        sys.modules[spec.name] = mod  # dataclasses resolve their module
        try:
            spec.loader.exec_module(mod)
        finally:
            sys.modules.pop(spec.name, None)
        return mod

    def test_code_defaults_match_group_vars(self):
        cfg = self._config()
        group = _top_level_scalars(ALL_YML)
        self.assertEqual(float(group["wake_confidence"]), cfg.DEFAULT_CONFIDENCE)
        self.assertEqual(
            float(group["wake_detector_vad_threshold"]),
            cfg.DEFAULT_WAKE_DETECTOR_VAD_THRESHOLD,
        )

    def test_config_dataclass_defaults_match_group_vars(self):
        """Direct Config(...) construction (test fixtures) must not carry a
        second, stale default for the detector VAD knob."""
        import dataclasses

        cfg = self._config()
        group = _top_level_scalars(ALL_YML)
        defaults = {f.name: f.default for f in dataclasses.fields(cfg.Config)}
        self.assertEqual(
            float(group["wake_detector_vad_threshold"]),
            defaults["wake_detector_vad_threshold"],
        )


PI_YML = REPO_ROOT / "deploy/ansible/inventory/group_vars/pi.yml"
VM_GROUP_YMLS = [
    REPO_ROOT / "deploy/ansible/inventory/group_vars/laptop_vms.yml",
    REPO_ROOT / "deploy/ansible/inventory/group_vars/ci_vms.yml",
    REPO_ROOT / "deploy/ansible/inventory/host_vars/radiobox-vm.yml",
]
WAKEWORD_QUADLET = (
    REPO_ROOT / "deploy/ansible/roles/quadlet_install/templates/radiobox-wakeword.container.j2"
)
ENV_RENDERING_TASKS = REPO_ROOT / "deploy/ansible/roles/env_rendering/tasks/main.yml"
VERIFY_TASKS = REPO_ROOT / "deploy/ansible/roles/verification/tasks/main.yml"
VERIFIER_WEIGHTS = REPO_ROOT / "deploy/satellite/models/verifier-hey_jarvis-2026-10-01.npz"
PI_VERIFIER_PATH = "/var/lib/radiobox/models/verifier-hey_jarvis.npz"


class WakeVerifierDeployTests(unittest.TestCase):
    """.scratch/wake-false-activation-reduction/05: the second-stage verifier
    is ON on the Pi (enforce) and OFF on the dev/CI VMs, whose fixture voice
    the verifier never saw."""

    def test_template_renders_the_three_verifier_env_lines(self):
        text = TEMPLATE.read_text()
        for line in (
            "RADIOBOX_WAKE_VERIFIER_PATH={{ wake_verifier_path }}\n",
            "RADIOBOX_WAKE_VERIFIER_THRESHOLD={{ wake_verifier_threshold }}\n",
            "RADIOBOX_WAKE_VERIFIER_MODE={{ wake_verifier_mode }}\n",
        ):
            self.assertIn(line, text)

    def test_all_yml_defaults_leave_the_verifier_off(self):
        # VM render: RADIOBOX_WAKE_VERIFIER_PATH= (empty -> verifier off).
        group = _top_level_scalars(ALL_YML)
        self.assertEqual(group["wake_verifier_path"], "")
        self.assertEqual(group["wake_verifier_threshold"], "0.62")
        self.assertEqual(group["wake_verifier_mode"], "enforce")

    def test_only_the_pi_turns_the_verifier_on(self):
        self.assertEqual(
            _top_level_scalars(PI_YML).get("wake_verifier_path"), PI_VERIFIER_PATH
        )
        for vm in VM_GROUP_YMLS:
            if vm.exists():
                self.assertNotIn("wake_verifier_path", _top_level_scalars(vm), vm)

    def test_code_defaults_match_group_vars(self):
        cfg = WakeKnobCodeDefaultsPinTests()._config()
        group = _top_level_scalars(ALL_YML)
        self.assertEqual(float(group["wake_verifier_threshold"]), cfg.DEFAULT_WAKE_VERIFIER_THRESHOLD)
        self.assertEqual(group["wake_verifier_mode"], cfg.DEFAULT_WAKE_VERIFIER_MODE)

    def test_weights_are_committed(self):
        self.assertTrue(VERIFIER_WEIGHTS.is_file())

    def test_models_dir_is_created_and_weights_copied_undated(self):
        tasks = ENV_RENDERING_TASKS.read_text()
        # rootful podman will not create a missing bind-mount source.
        self.assertRegex(
            tasks,
            r'path: "\{\{ radiobox_lib_dir \}\}/models"\s*\n\s*state: directory',
        )
        self.assertIn(
            'src: "{{ playbook_dir }}/../../deploy/satellite/models/verifier-hey_jarvis-2026-10-01.npz"',
            tasks,
        )
        self.assertIn('dest: "{{ radiobox_lib_dir }}/models/verifier-hey_jarvis.npz"', tasks)

    def test_wakeword_quadlet_mounts_models_read_only(self):
        self.assertIn(
            "Volume=/var/lib/radiobox/models:/var/lib/radiobox/models:ro\n",
            WAKEWORD_QUADLET.read_text(),
        )

    def test_verify_checks_the_weights_when_enabled(self):
        text = VERIFY_TASKS.read_text()
        self.assertIn("wake_verifier_path", text)
        self.assertIn("RADIOBOX_WAKE_VERIFIER_PATH=", text)



class A10GateNudgeDeployTests(unittest.TestCase):
    """.scratch/wake-warmup-boop-race/02: the satellite nudges the A10's line-in
    gate over its API on the Pi (the only host with an A10); off on the VMs."""

    def test_template_renders_the_nudge_env_lines(self):
        text = TEMPLATE.read_text()
        self.assertIn("RADIOBOX_A10_GATE_NUDGE_ENABLED={{ a10_gate_nudge_enabled }}\n", text)
        self.assertIn("RADIOBOX_A10_HOST={{ a10_host }}", text)

    def test_orchestrator_renders_the_same_nudge_flag(self):
        # wake-warmup-boop-race/04: the orchestrator's unprompted-speech nudge
        # reads the SAME inventory flag, so the pi.yml rollback stops both.
        text = (TEMPLATE.parent / "orchestrator.env.j2").read_text()
        self.assertIn(
            "RADIOBOX_A10_GATE_NUDGE_ENABLED={{ a10_gate_nudge_enabled | default('false') }}\n",
            text,
        )

    def test_all_yml_defaults_leave_the_nudge_off(self):
        group = _top_level_scalars(ALL_YML)
        self.assertEqual(group["a10_gate_nudge_enabled"], "false")
        self.assertEqual(group["a10_host"], "")

    def test_only_the_pi_turns_the_nudge_on(self):
        pi = _top_level_scalars(PI_YML)
        self.assertEqual(pi.get("a10_gate_nudge_enabled"), "true")
        self.assertTrue(pi.get("a10_host"))
        for vm in VM_GROUP_YMLS:
            if vm.exists():
                self.assertNotIn("a10_gate_nudge_enabled", _top_level_scalars(vm), vm)

class WakeNearMissDeployTests(unittest.TestCase):
    """.scratch/family-voice-recognition-gap/01 A.3: near-miss knobs are
    rendered into wakeword.env and group_vars match the code defaults."""

    def test_template_renders_the_near_miss_env_lines(self):
        text = TEMPLATE.read_text()
        self.assertIn("RADIOBOX_WAKE_NEAR_MISS_FLOOR={{ wake_near_miss_floor }}\n", text)
        self.assertIn(
            "RADIOBOX_WAKE_NEAR_MISS_INTERVAL_S={{ wake_near_miss_interval_s }}\n", text
        )

    def test_code_defaults_match_group_vars(self):
        cfg = WakeKnobCodeDefaultsPinTests()._config()
        group = _top_level_scalars(ALL_YML)
        self.assertEqual(float(group["wake_near_miss_floor"]), cfg.DEFAULT_WAKE_NEAR_MISS_FLOOR)
        self.assertEqual(
            float(group["wake_near_miss_interval_s"]), cfg.DEFAULT_WAKE_NEAR_MISS_INTERVAL_S
        )


class WakeVadNoSpeechDeployTests(unittest.TestCase):
    """.scratch/satellite-post-wake-endpointing/01: the window-1 no-speech grace
    is inventory (800 ms), rendered into wakeword.env, and the code default
    matches it. Rollback = set the inventory value back to "500"."""

    def test_template_renders_the_vad_no_speech_line(self):
        self.assertIn(
            "RADIOBOX_WAKE_VAD_NO_SPEECH_MS={{ wake_vad_no_speech_ms }}\n",
            TEMPLATE.read_text(),
        )

    def test_all_yml_sets_800(self):
        self.assertEqual(_top_level_scalars(ALL_YML)["wake_vad_no_speech_ms"], "800")

    def test_code_default_matches_group_vars(self):
        cfg = WakeKnobCodeDefaultsPinTests()._config()
        group = _top_level_scalars(ALL_YML)
        self.assertEqual(int(group["wake_vad_no_speech_ms"]), cfg.DEFAULT_VAD_NO_SPEECH_MS)
        self.assertEqual(cfg.DEFAULT_VAD_NO_SPEECH_MS, 800)


if __name__ == "__main__":
    unittest.main()