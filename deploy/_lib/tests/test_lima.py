"""Run from repo root: python3 -m unittest discover -s deploy/_lib/tests -t ."""

from __future__ import annotations

import subprocess
import sys
import tempfile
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

    def test_vm_user_defaults_to_current_user(self):
        cfg = bootstrap_lima_vm.make_config(env={}, current_user="alice")
        self.assertEqual(cfg.vm_user, "alice")

    def test_vm_user_can_be_overridden(self):
        cfg = bootstrap_lima_vm.make_config(
            env={"VM_USER": "guest-user"}, current_user="alice"
        )
        self.assertEqual(cfg.vm_user, "guest-user")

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

    def test_find_local_ssh_public_key_prefers_explicit_path(self):
        with tempfile.TemporaryDirectory() as tmpdir:
            key_path = Path(tmpdir) / "custom.pub"
            key_path.write_text("ssh-ed25519 AAAA test")
            found = bootstrap_lima_vm.find_local_ssh_public_key(str(key_path))
        self.assertEqual(found, key_path)

    def test_assert_ssh_reachable_in_dry_run_uses_placeholder_endpoint(self):
        cfg = bootstrap_lima_vm.make_config(env={"INSTANCE_NAME": "vm", "VM_TYPE": "qemu"})
        runner = bootstrap_lima_vm.Runner(True)
        self.assertEqual(
            bootstrap_lima_vm.assert_ssh_reachable(runner, cfg),
            ("127.0.0.1", "0"),
        )

    def test_assert_ssh_reachable_uses_matching_private_key(self):
        cfg = bootstrap_lima_vm.make_config(env={"INSTANCE_NAME": "vm", "VM_TYPE": "vz"})
        with tempfile.TemporaryDirectory() as tmpdir:
            public_key = Path(tmpdir) / "id_ed25519.pub"
            private_key = Path(tmpdir) / "id_ed25519"
            public_key.write_text("ssh-ed25519 AAAA test")
            private_key.write_text("PRIVATE KEY")

            class RecordingRunner(bootstrap_lima_vm.Runner):
                def __init__(self) -> None:
                    super().__init__(False)
                    self.calls: list[list[str]] = []

                def run(self, argv, *, check=True, capture_output=False):
                    self.calls.append(argv)
                    return subprocess.CompletedProcess(argv, 0, "", "")

            runner = RecordingRunner()
            original = lima.instance_ssh_address
            try:
                lima.instance_ssh_address = lambda _: "127.0.0.1:65022"  # type: ignore[assignment]
                bootstrap_lima_vm.assert_ssh_reachable(runner, cfg, public_key)
            finally:
                lima.instance_ssh_address = original  # type: ignore[assignment]

            self.assertEqual(len(runner.calls), 1)
            argv = runner.calls[0]
            self.assertIn("-i", argv)
            self.assertEqual(argv[argv.index("-i") + 1], str(private_key))
            self.assertIn("IdentitiesOnly=yes", argv)

    def test_guest_login_setup_script_resolves_existing_home_directory(self):
        script = bootstrap_lima_vm.build_guest_login_user_script(
            "mazdahewitt",
            "/tmp/radiobox-local-user-key.pub",
        )

        self.assertIn("home_dir=\"$(getent passwd 'mazdahewitt' | cut -d: -f6)\"", script)
        self.assertNotIn("/home/mazdahewitt/.ssh", script)

    def test_ensure_guest_login_user_creates_writable_staging_dir_before_copy(self):
        cfg = bootstrap_lima_vm.make_config(
            env={"INSTANCE_NAME": "radiobox-lima-test", "VM_USER": "mazdahewitt"}
        )

        class RecordingRunner(bootstrap_lima_vm.Runner):
            def __init__(self) -> None:
                super().__init__(False)
                self.calls: list[list[str]] = []

            def run(self, argv, *, check=True, capture_output=False):
                self.calls.append(argv)
                return subprocess.CompletedProcess(argv, 0, "", "")

        runner = RecordingRunner()

        with tempfile.TemporaryDirectory() as tmpdir:
            ssh_key_path = Path(tmpdir) / "id_ed25519.pub"
            ssh_key_path.write_text("ssh-ed25519 AAAA test")

            bootstrap_lima_vm.ensure_guest_login_user(runner, cfg, ssh_key_path)

        self.assertEqual(len(runner.calls), 3)
        self.assertEqual(
            runner.calls[0],
            [
                "limactl",
                "shell",
                "radiobox-lima-test",
                "--",
                "sudo",
                "install",
                "-d",
                "-m",
                "1777",
                "/tmp/radiobox-agent",
            ],
        )
        self.assertEqual(
            runner.calls[1],
            [
                "limactl",
                "copy",
                str(ssh_key_path),
                "radiobox-lima-test:/tmp/radiobox-agent/radiobox-local-user-key.pub",
            ],
        )
        self.assertEqual(runner.calls[2][0:4], ["limactl", "shell", "radiobox-lima-test", "--"])
        self.assertIn(
            "cat '/tmp/radiobox-agent/radiobox-local-user-key.pub'",
            runner.calls[2][-1],
        )
