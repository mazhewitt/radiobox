"""Run from repo root: python3 -m unittest discover -s deploy/vm/tests -t deploy/vm."""

from __future__ import annotations

import io
import os
import shlex
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import bootstrap_multipass_vm as bs  # noqa: E402


class MakeConfigTests(unittest.TestCase):
    def test_defaults(self):
        cfg = bs.make_config(env={}, current_user="alice")
        self.assertEqual(cfg.instance_name, "radiobox-vm")
        self.assertEqual(cfg.vm_image, "24.04")
        self.assertEqual(cfg.vm_cpus, "2")
        self.assertEqual(cfg.vm_memory, "4G")
        self.assertEqual(cfg.vm_disk, "20G")
        self.assertEqual(cfg.bootstrap_user, "ubuntu")
        self.assertEqual(cfg.local_user, "alice")
        self.assertEqual(cfg.vm_user, "alice")
        self.assertEqual(cfg.vm_deploy_path, "/home/alice/vm-service")
        self.assertEqual(cfg.local_ssh_public_key_path, "")
        self.assertTrue(cfg.write_local_env)
        self.assertTrue(cfg.run_smoke_test)
        self.assertEqual(cfg.expect_vpn_connected, "")
        self.assertFalse(cfg.dry_run)

    def test_overrides_from_env(self):
        cfg = bs.make_config(
            env={
                "INSTANCE_NAME": "myvm",
                "VM_CPUS": "4",
                "VM_MEMORY": "8G",
                "LOCAL_USER": "bob",
                "VM_USER": "deploy",
                "VM_DEPLOY_PATH": "/srv/app",
                "DRY_RUN": "1",
                "WRITE_LOCAL_ENV": "0",
                "RUN_SMOKE_TEST": "false",
                "EXPECT_VPN_CONNECTED": "true",
            },
            current_user="alice",
        )
        self.assertEqual(cfg.instance_name, "myvm")
        self.assertEqual(cfg.vm_cpus, "4")
        self.assertEqual(cfg.vm_memory, "8G")
        self.assertEqual(cfg.local_user, "bob")
        self.assertEqual(cfg.vm_user, "deploy")
        self.assertEqual(cfg.vm_deploy_path, "/srv/app")
        self.assertTrue(cfg.dry_run)
        self.assertFalse(cfg.write_local_env)
        self.assertFalse(cfg.run_smoke_test)
        self.assertEqual(cfg.expect_vpn_connected, "true")

    def test_vm_user_defaults_to_local_user(self):
        cfg = bs.make_config(env={"LOCAL_USER": "charlie"}, current_user="alice")
        self.assertEqual(cfg.vm_user, "charlie")

    def test_deploy_path_uses_vm_user(self):
        cfg = bs.make_config(env={"VM_USER": "service"}, current_user="alice")
        self.assertEqual(cfg.vm_deploy_path, "/home/service/vm-service")


class FindLocalSSHPublicKeyTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name)
        (self.home / ".ssh").mkdir()

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def write_key(self, name: str) -> Path:
        path = self.home / ".ssh" / name
        path.write_text(f"ssh-{name} fake\n")
        return path

    def test_explicit_path_wins(self):
        explicit = self.write_key("custom_key.pub")
        result = bs.find_local_ssh_public_key(str(explicit), home=self.home)
        self.assertEqual(result, explicit)

    def test_explicit_missing_raises(self):
        with self.assertRaisesRegex(FileNotFoundError, "does not exist"):
            bs.find_local_ssh_public_key("/nonexistent/key.pub", home=self.home)

    def test_prefers_ed25519_over_rsa(self):
        ed = self.write_key("id_ed25519.pub")
        self.write_key("id_rsa.pub")
        result = bs.find_local_ssh_public_key(home=self.home)
        self.assertEqual(result, ed)

    def test_falls_back_to_rsa(self):
        rsa = self.write_key("id_rsa.pub")
        result = bs.find_local_ssh_public_key(home=self.home)
        self.assertEqual(result, rsa)

    def test_raises_when_no_key_found(self):
        with self.assertRaisesRegex(FileNotFoundError, "no local SSH public key"):
            bs.find_local_ssh_public_key(home=self.home)


class BuildSeedEnvContentsTests(unittest.TestCase):
    def setUp(self) -> None:
        f = tempfile.NamedTemporaryFile(mode="w", suffix=".env", delete=False)
        f.close()
        self.path = Path(f.name)

    def tearDown(self) -> None:
        if self.path.exists():
            self.path.unlink()

    def parse(self, output: str) -> dict[str, str]:
        return dict(line.split("=", 1) for line in output.strip().splitlines())

    def test_includes_chromium_binary_always(self):
        self.path.write_text("BBC_ID_EMAIL=alice@example.com\n")
        out = bs.build_seed_env_contents(self.path, "/usr/bin/chromium")
        parsed = self.parse(out)
        self.assertEqual(parsed["CHROMIUM_BINARY"], "/usr/bin/chromium")

    def test_applies_defaults_when_keys_absent(self):
        self.path.write_text("")
        out = bs.build_seed_env_contents(self.path, "/usr/bin/chromium")
        parsed = self.parse(out)
        self.assertEqual(parsed["STORAGE_STATE_PATH"], "bbc-storage-state.json")
        self.assertEqual(parsed["PORT"], "3000")
        self.assertEqual(parsed["HOST"], "0.0.0.0")
        self.assertEqual(parsed["CDP_PORT"], "9222")

    def test_explicit_values_win_over_defaults(self):
        self.path.write_text("PORT=4000\n")
        out = bs.build_seed_env_contents(self.path, "/x")
        self.assertEqual(self.parse(out)["PORT"], "4000")

    def test_handles_missing_local_env_file(self):
        self.path.unlink()
        out = bs.build_seed_env_contents(self.path, "/x")
        parsed = self.parse(out)
        self.assertEqual(parsed["CHROMIUM_BINARY"], "/x")
        self.assertEqual(parsed["PORT"], "3000")
        self.assertNotIn("BBC_ID_EMAIL", parsed)

    def test_excludes_empty_credentials(self):
        self.path.write_text("BBC_ID_EMAIL=\nBBC_ID_PASSWORD=hunter2\n")
        out = bs.build_seed_env_contents(self.path, "/x")
        parsed = self.parse(out)
        self.assertNotIn("BBC_ID_EMAIL", parsed)
        self.assertEqual(parsed["BBC_ID_PASSWORD"], "hunter2")


class RunnerTests(unittest.TestCase):
    def test_dry_run_prints_quoted_command_and_returns_success(self):
        runner = bs.Runner(dry_run=True)
        with patch("sys.stdout", new_callable=io.StringIO) as out:
            result = runner.run(["echo", "hello world", "$HOME"])
        self.assertEqual(result.returncode, 0)
        printed = out.getvalue().strip()
        self.assertTrue(printed.startswith("+ "))
        # The script's argv should round-trip through shlex.split.
        round_trip = shlex.split(printed[2:])
        self.assertEqual(round_trip, ["echo", "hello world", "$HOME"])

    def test_real_run_invokes_subprocess(self):
        runner = bs.Runner(dry_run=False)
        with patch("subprocess.run") as mock_run:
            mock_run.return_value = subprocess.CompletedProcess(
                ["true"], 0, "", ""
            )
            runner.run(["true"])
        mock_run.assert_called_once()
        call_argv, call_kwargs = mock_run.call_args
        self.assertEqual(call_argv[0], ["true"])
        self.assertTrue(call_kwargs["check"])
        self.assertTrue(call_kwargs["text"])

    def test_check_false_propagates(self):
        runner = bs.Runner(dry_run=False)
        with patch("subprocess.run") as mock_run:
            mock_run.return_value = subprocess.CompletedProcess(["x"], 1, "", "")
            runner.run(["x"], check=False)
        _, call_kwargs = mock_run.call_args
        self.assertFalse(call_kwargs["check"])


class _Dirs(unittest.TestCase):
    """Sanity check that the script's path expectations are intact."""

    def test_repo_root_contains_vm_service(self):
        self.assertTrue((bs.REPO_ROOT / "vm-service").is_dir())

    def test_script_dir_is_deploy_vm(self):
        self.assertTrue(bs.SCRIPT_DIR.name == "vm")
        self.assertTrue((bs.SCRIPT_DIR / "setup.sh").is_file())


if __name__ == "__main__":
    unittest.main()
