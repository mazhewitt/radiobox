"""Run from repo root: python3 -m unittest discover -s deploy/_lib/tests -t ."""

from __future__ import annotations

import shlex
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3]))

from deploy._lib import remote  # noqa: E402


class ResolveTargetTests(unittest.TestCase):
    def test_defaults_to_multipass_when_instance_set(self):
        target = remote.resolve_target(instance_name="radiobox-vm")
        self.assertEqual(target.provider, "multipass")
        self.assertEqual(target.user, "ubuntu")  # default
        self.assertEqual(target.instance_name, "radiobox-vm")

    def test_defaults_to_ssh_when_no_instance(self):
        target = remote.resolve_target(host="10.0.0.1", user="alice")
        self.assertEqual(target.provider, "ssh")
        self.assertEqual(target.host, "10.0.0.1")
        self.assertEqual(target.user, "alice")

    def test_explicit_provider_overrides_inference(self):
        target = remote.resolve_target(
            provider="ssh",
            instance_name="ignored",
            host="h",
            user="u",
        )
        self.assertEqual(target.provider, "ssh")

    def test_multipass_keeps_explicit_user(self):
        target = remote.resolve_target(
            provider="multipass", instance_name="vm", user="alice"
        )
        self.assertEqual(target.user, "alice")

    def test_multipass_requires_instance_name(self):
        with self.assertRaisesRegex(remote.TargetError, "VM_INSTANCE_NAME"):
            remote.resolve_target(provider="multipass")

    def test_ssh_requires_host(self):
        with self.assertRaisesRegex(remote.TargetError, "VM_HOST"):
            remote.resolve_target(provider="ssh", user="alice")

    def test_ssh_requires_user(self):
        with self.assertRaisesRegex(remote.TargetError, "VM_USER"):
            remote.resolve_target(provider="ssh", host="h")

    def test_unknown_provider_rejected(self):
        with self.assertRaisesRegex(remote.TargetError, "must be 'multipass' or 'ssh'"):
            remote.resolve_target(provider="docker", host="h", user="u")

    def test_empty_provider_treated_as_unset(self):
        target = remote.resolve_target(provider="", instance_name="vm")
        self.assertEqual(target.provider, "multipass")


class BuildRemoteTargetTests(unittest.TestCase):
    def test_combines_user_and_host(self):
        target = remote.VMTarget(provider="ssh", host="10.0.0.1", user="alice")
        self.assertEqual(remote.build_remote_target(target), "alice@10.0.0.1")

    def test_raises_when_host_missing(self):
        target = remote.VMTarget(provider="ssh", user="alice")
        with self.assertRaises(remote.TargetError):
            remote.build_remote_target(target)


class BuildRunRemoteArgvMultipassTests(unittest.TestCase):
    def setUp(self) -> None:
        self.target = remote.VMTarget(
            provider="multipass", instance_name="radiobox-vm", user="alice"
        )

    def test_user_invocation(self):
        argv = remote.build_run_remote_argv(self.target, "echo hi")
        self.assertEqual(
            argv,
            [
                "multipass", "exec", "radiobox-vm", "--",
                "sudo", "-H", "-u", "alice",
                "env", "HOME=/home/alice",
                "bash", "-lc", "echo hi",
            ],
        )

    def test_root_invocation_drops_user_env(self):
        argv = remote.build_run_remote_argv(self.target, "apt-get update", as_root=True)
        self.assertEqual(
            argv,
            [
                "multipass", "exec", "radiobox-vm", "--",
                "sudo", "bash", "-lc", "apt-get update",
            ],
        )

    def test_script_passed_as_single_argv_element(self):
        # Multipass forwards argv directly, so embedded shell metachars must
        # remain a single element rather than be split.
        script = "echo 'hi there'; echo $HOME"
        argv = remote.build_run_remote_argv(self.target, script)
        self.assertEqual(argv[-1], script)
        self.assertEqual(argv[-2], "-lc")

    def test_missing_instance_name_rejected(self):
        target = remote.VMTarget(provider="multipass", user="alice")
        with self.assertRaises(remote.TargetError):
            remote.build_run_remote_argv(target, "echo hi")

    def test_missing_user_rejected_for_user_invocation(self):
        target = remote.VMTarget(provider="multipass", instance_name="vm")
        with self.assertRaises(remote.TargetError):
            remote.build_run_remote_argv(target, "echo hi")

    def test_missing_user_allowed_for_root_invocation(self):
        # Root path doesn't reference VM_USER, so it shouldn't fail on it.
        target = remote.VMTarget(provider="multipass", instance_name="vm")
        argv = remote.build_run_remote_argv(target, "id", as_root=True)
        self.assertIn("--", argv)


class BuildRunRemoteArgvSSHTests(unittest.TestCase):
    def setUp(self) -> None:
        self.target = remote.VMTarget(
            provider="ssh", host="10.0.0.1", user="alice"
        )

    def test_user_invocation_quotes_script_for_ssh(self):
        argv = remote.build_run_remote_argv(self.target, "echo 'hi there'")
        self.assertEqual(argv[0], "ssh")
        self.assertEqual(argv[1], "alice@10.0.0.1")
        # The third argv element is the single command line ssh sends to the
        # remote shell. Round-tripping through shlex.split must reproduce the
        # original `bash -lc <script>` argv.
        round_trip = shlex.split(argv[2])
        self.assertEqual(round_trip, ["bash", "-lc", "echo 'hi there'"])

    def test_root_invocation_prefixes_sudo(self):
        argv = remote.build_run_remote_argv(self.target, "id", as_root=True)
        round_trip = shlex.split(argv[2])
        self.assertEqual(round_trip, ["sudo", "bash", "-lc", "id"])

    def test_script_with_metachars_survives_round_trip(self):
        script = "echo $USER && ls; cat /etc/hostname"
        argv = remote.build_run_remote_argv(self.target, script)
        round_trip = shlex.split(argv[2])
        self.assertEqual(round_trip[-1], script)


class BuildCopyToGuestArgvTests(unittest.TestCase):
    def test_multipass_file(self):
        target = remote.VMTarget(
            provider="multipass", instance_name="vm", user="alice"
        )
        argv = remote.build_copy_to_guest_argv(target, "/local/x.txt", "/tmp/x.txt")
        self.assertEqual(
            argv,
            ["multipass", "transfer", "/local/x.txt", "vm:/tmp/x.txt"],
        )

    def test_multipass_recursive(self):
        target = remote.VMTarget(
            provider="multipass", instance_name="vm", user="alice"
        )
        argv = remote.build_copy_to_guest_argv(
            target, "/local/dir", "/tmp/", recursive=True
        )
        self.assertEqual(argv[0:3], ["multipass", "transfer", "-r"])
        self.assertEqual(argv[-1], "vm:/tmp/")

    def test_ssh_file(self):
        target = remote.VMTarget(provider="ssh", host="10.0.0.1", user="alice")
        argv = remote.build_copy_to_guest_argv(target, "/local/x.txt", "/tmp/x.txt")
        self.assertEqual(argv, ["scp", "/local/x.txt", "alice@10.0.0.1:/tmp/x.txt"])

    def test_ssh_recursive(self):
        target = remote.VMTarget(provider="ssh", host="10.0.0.1", user="alice")
        argv = remote.build_copy_to_guest_argv(
            target, "/local/dir", "/tmp/", recursive=True
        )
        self.assertEqual(argv[0:2], ["scp", "-r"])

    def test_multipass_missing_instance(self):
        target = remote.VMTarget(provider="multipass", user="alice")
        with self.assertRaises(remote.TargetError):
            remote.build_copy_to_guest_argv(target, "/x", "/y")


if __name__ == "__main__":
    unittest.main()
