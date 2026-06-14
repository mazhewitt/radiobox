"""Run from repo root: python3 -m unittest deploy._lib.tests.test_kitchen_mic_source

Guards the dev-VM "mirror the Pi" capture path (pipewire-airplay-zones §3.5).

On the Pi the wakeword captures THROUGH the PipeWire engine: a `kitchen_mic`
source (the XVF mic, renamed by WirePlumber) feeds the `kitchen_capture` ALSA
PCM that the wakeword opens. The dev VM has no XVF and WirePlumber enumerates no
ALSA cards in-container, so the engine must synthesize `kitchen_mic` EXPLICITLY
— symmetric with how it already synthesizes the `kitchen` sink from
RADIOBOX_KITCHEN_ALSA_PATH. This test pins that wiring so the VM keeps capturing
via PipeWire (like the Pi) instead of regressing to a raw-ALSA `hw:0,0` hack
that Fusion's HD-Audio cannot satisfy at 16 kHz.

Dependency-free text assertions, matching the other deploy tests.
"""

from __future__ import annotations

import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]

ENTRYPOINT = REPO_ROOT / "pipewire/entrypoint.sh"
QUADLET = (
    REPO_ROOT
    / "deploy/ansible/roles/quadlet_install/templates/radiobox-pipewire.container.j2"
)
VM_HOST_VARS = (
    REPO_ROOT / "deploy/ansible/inventory/host_vars/radiobox-vm.yml"
)


class KitchenMicEntrypointTests(unittest.TestCase):
    def setUp(self):
        self.entrypoint = ENTRYPOINT.read_text()

    def test_entrypoint_gates_on_mic_env(self):
        self.assertIn("RADIOBOX_KITCHEN_MIC_ALSA_PATH", self.entrypoint)

    def test_entrypoint_creates_kitchen_mic_source(self):
        # The synthesized node must be an Audio/Source named kitchen_mic on the
        # ALSA capture PCM — that is the node `kitchen_capture` binds to.
        self.assertIn("api.alsa.pcm.source", self.entrypoint)
        self.assertIn('node.name        = "kitchen_mic"', self.entrypoint)
        self.assertIn('media.class      = "Audio/Source"', self.entrypoint)
        self.assertIn(
            'api.alsa.path    = "${RADIOBOX_KITCHEN_MIC_ALSA_PATH}"',
            self.entrypoint,
        )

    def test_entrypoint_unmutes_capture_mixer(self):
        # The Fusion HD-Audio card boots with Capture muted/zero-gain → digital
        # silence. The engine must unmute + raise capture so the host mic reaches
        # the wake loop. Without this, kitchen_mic exists but only carries silence.
        self.assertIn("set_kitchen_mic_capture_level", self.entrypoint)
        self.assertIn("sset Capture 100% cap unmute", self.entrypoint)

    def test_entrypoint_unmutes_playback_mixer(self):
        # The card also boots with Master muted → the kitchen sink plays silence.
        # The engine must unmute playback so audio reaches the Mac speakers.
        self.assertIn("set_kitchen_playback_level", self.entrypoint)
        self.assertIn("sset Master 100% unmute", self.entrypoint)


class KitchenMicQuadletTests(unittest.TestCase):
    def test_quadlet_passes_mic_env(self):
        quadlet = QUADLET.read_text()
        self.assertIn(
            "Environment=RADIOBOX_KITCHEN_MIC_ALSA_PATH="
            "{{ pipewire_kitchen_mic_alsa_path | default('') }}",
            quadlet,
        )


class KitchenMicVmHostVarsTests(unittest.TestCase):
    def setUp(self):
        self.host_vars = VM_HOST_VARS.read_text()

    def test_vm_sets_mic_alsa_path(self):
        self.assertRegex(
            self.host_vars,
            r"(?m)^pipewire_kitchen_mic_alsa_path:\s*[\"']?hw:0,0[\"']?\s*$",
        )

    def test_vm_wakeword_captures_via_pipewire(self):
        # No raw-ALSA capture device override: the VM must capture through the
        # engine via kitchen_capture, like the Pi.
        self.assertRegex(
            self.host_vars,
            r"(?m)^wake_capture_device:\s*[\"']?kitchen_capture[\"']?",
        )


if __name__ == "__main__":
    unittest.main()
