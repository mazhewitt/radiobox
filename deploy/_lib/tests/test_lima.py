"""Run from repo root: python3 -m unittest discover -s deploy/_lib/tests -t ."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3]))

from deploy._lib import lima  # noqa: E402
from deploy.vm import bootstrap_lima_vm  # noqa: E402


SAMPLE_LIST_OUTPUT = """\
{
  "name": "radiobox-a",
  "status": "Running",
  "sshAddress": "127.0.0.1",
  "sshLocalPort": 65021
}
{
  "name": "radiobox-b",
  "status": "Stopped"
}
"""


class ParseInstancesTests(unittest.TestCase):
    def test_parses_concatenated_objects(self):
        instances = lima.parse_instances(SAMPLE_LIST_OUTPUT)
        self.assertEqual(len(instances), 2)
        self.assertEqual(instances[0]["name"], "radiobox-a")
        self.assertEqual(instances[1]["name"], "radiobox-b")

    def test_empty_output(self):
        self.assertEqual(lima.parse_instances("\n\n"), [])


class InstanceLookupTests(unittest.TestCase):
    def setUp(self) -> None:
        self.instances = lima.parse_instances(SAMPLE_LIST_OUTPUT)

    def test_get_instance(self):
        instance = next(i for i in self.instances if i.get("name") == "radiobox-a")
        self.assertEqual(instance.get("status"), "Running")

    def test_state_and_ssh_helpers_with_monkeypatch(self):
        original = lima.list_instances
        try:
            lima.list_instances = lambda: self.instances  # type: ignore[assignment]
            self.assertTrue(lima.instance_exists("radiobox-a"))
            self.assertFalse(lima.instance_exists("missing"))
            self.assertEqual(lima.instance_state("radiobox-b"), "Stopped")
            self.assertEqual(
                lima.instance_ssh_address("radiobox-a"),
                "127.0.0.1:65021",
            )
            self.assertIsNone(lima.instance_ssh_address("radiobox-b"))
        finally:
            lima.list_instances = original  # type: ignore[assignment]


if __name__ == "__main__":
    unittest.main()


class BootstrapLimaConfigTests(unittest.TestCase):
    def test_defaults_to_vz_audio_for_vz_vm(self):
        cfg = bootstrap_lima_vm.make_config(env={})
        self.assertEqual(cfg.vm_type, "vz")
        self.assertEqual(cfg.audio_device, "vz")

    def test_qemu_does_not_force_vz_audio(self):
        cfg = bootstrap_lima_vm.make_config(env={"VM_TYPE": "qemu"})
        self.assertEqual(cfg.vm_type, "qemu")
        self.assertIsNone(cfg.audio_device)

    def test_deploy_resolver_defaults_to_true(self):
        cfg = bootstrap_lima_vm.make_config(env={})
        self.assertTrue(cfg.deploy_resolver)

    def test_deploy_resolver_can_be_disabled_for_harness_bootstrap(self):
        cfg = bootstrap_lima_vm.make_config(env={"DEPLOY_RESOLVER": "0"})
        self.assertFalse(cfg.deploy_resolver)

    def test_build_lima_start_argv_omits_audio_when_unset(self):
        cfg = bootstrap_lima_vm.make_config(
            env={"INSTANCE_NAME": "vm", "VM_TYPE": "qemu"}
        )
        argv = bootstrap_lima_vm.build_lima_start_argv(cfg)
        self.assertIn("qemu", argv)
        self.assertIn("--mount-none", argv)
        self.assertNotIn('.audio.device="vz"', argv)

    def test_build_lima_start_argv_includes_audio_when_set(self):
        cfg = bootstrap_lima_vm.make_config(
            env={"INSTANCE_NAME": "vm", "VM_TYPE": "qemu", "LIMA_AUDIO_DEVICE": "alsa"}
        )
        argv = bootstrap_lima_vm.build_lima_start_argv(cfg)
        self.assertIn("--set", argv)
        self.assertIn('.audio.device="alsa"', argv)

    def test_build_guest_setup_script_passes_vm_type(self):
        cfg = bootstrap_lima_vm.make_config(
            env={"INSTANCE_NAME": "vm", "VM_TYPE": "qemu", "VM_USER": "alice"}
        )
        script = bootstrap_lima_vm.build_guest_setup_script(
            cfg, "/tmp/radiobox-guest-setup.sh"
        )
        self.assertIn("VM_TYPE='qemu'", script)
        self.assertIn("bash '/tmp/radiobox-guest-setup.sh'", script)

    def test_guest_requests_reboot_in_dry_run_for_qemu(self):
        cfg = bootstrap_lima_vm.make_config(env={"INSTANCE_NAME": "vm", "VM_TYPE": "qemu"})
        runner = bootstrap_lima_vm.Runner(True)
        self.assertTrue(bootstrap_lima_vm.guest_requests_reboot(runner, cfg))

    def test_guest_requests_reboot_in_dry_run_for_vz(self):
        cfg = bootstrap_lima_vm.make_config(env={"INSTANCE_NAME": "vm", "VM_TYPE": "vz"})
        runner = bootstrap_lima_vm.Runner(True)
        self.assertFalse(bootstrap_lima_vm.guest_requests_reboot(runner, cfg))
