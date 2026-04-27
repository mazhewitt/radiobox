"""Run from repo root: python3 -m unittest discover -s deploy/vm/tests -t ."""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import deploy_vm as deploy_mod  # noqa: E402


class _TmpEnv(unittest.TestCase):
    def setUp(self) -> None:
        f = tempfile.NamedTemporaryFile(mode="w", suffix=".env", delete=False)
        f.close()
        self.path = Path(f.name)

    def tearDown(self) -> None:
        if self.path.exists():
            self.path.unlink()

    def write(self, content: str) -> None:
        self.path.write_text(content)


class BuildGuestEnvContentsTests(_TmpEnv):
    def parse(self, output: str) -> dict[str, str]:
        return dict(line.split("=", 1) for line in output.strip().splitlines())

    def test_includes_explicit_keys(self):
        self.write(
            "BBC_ID_EMAIL=alice@example.com\n"
            "BBC_ID_PASSWORD=hunter2\n"
            "BROWSER_BINARY_PATH=/usr/bin/chromium\n"
            "CDP_URL=http://127.0.0.1:9222\n"
        )
        out = deploy_mod.build_guest_env_contents(self.path)
        parsed = self.parse(out)
        self.assertEqual(parsed["BBC_ID_EMAIL"], "alice@example.com")
        self.assertEqual(parsed["BBC_ID_PASSWORD"], "hunter2")
        self.assertEqual(parsed["BROWSER_BINARY_PATH"], "/usr/bin/chromium")
        self.assertEqual(parsed["CDP_URL"], "http://127.0.0.1:9222")

    def test_applies_defaults_when_keys_absent(self):
        self.write("BBC_ID_EMAIL=alice@example.com\n")
        out = deploy_mod.build_guest_env_contents(self.path)
        parsed = self.parse(out)
        self.assertEqual(parsed["STORAGE_STATE_PATH"], "bbc-storage-state.json")
        self.assertEqual(parsed["PORT"], "3000")
        self.assertEqual(parsed["HOST"], "0.0.0.0")
        self.assertEqual(parsed["CDP_PORT"], "9222")

    def test_does_not_override_explicit_values_with_defaults(self):
        self.write("PORT=4000\nHOST=127.0.0.1\n")
        out = deploy_mod.build_guest_env_contents(self.path)
        parsed = self.parse(out)
        self.assertEqual(parsed["PORT"], "4000")
        self.assertEqual(parsed["HOST"], "127.0.0.1")

    def test_nordvpn_group_default_used_when_unset(self):
        self.write("BBC_ID_EMAIL=x\n")
        out = deploy_mod.build_guest_env_contents(self.path, nord_group_default="us")
        parsed = self.parse(out)
        self.assertEqual(parsed["NORDVPN_CONNECT_GROUP"], "us")

    def test_nordvpn_group_explicit_wins_over_default(self):
        self.write("NORDVPN_CONNECT_GROUP=de\n")
        out = deploy_mod.build_guest_env_contents(self.path, nord_group_default="us")
        parsed = self.parse(out)
        self.assertEqual(parsed["NORDVPN_CONNECT_GROUP"], "de")

    def test_excludes_empty_credentials(self):
        # Empty credential should NOT appear in output (matches bash
        # `append_env_if_set`, which skips empty values).
        self.write("BBC_ID_EMAIL=\nBBC_ID_PASSWORD=hunter2\n")
        out = deploy_mod.build_guest_env_contents(self.path)
        parsed = self.parse(out)
        self.assertNotIn("BBC_ID_EMAIL", parsed)
        self.assertEqual(parsed["BBC_ID_PASSWORD"], "hunter2")

    def test_output_is_newline_terminated(self):
        self.write("BBC_ID_EMAIL=x\n")
        out = deploy_mod.build_guest_env_contents(self.path)
        self.assertTrue(out.endswith("\n"))

    def test_does_not_include_vm_target_keys(self):
        # Keys like VM_HOST, VM_PROVIDER must stay on the host side; they
        # are not part of the guest env contract.
        self.write("VM_HOST=10.0.0.1\nVM_USER=alice\nBBC_ID_EMAIL=x\n")
        out = deploy_mod.build_guest_env_contents(self.path)
        parsed = self.parse(out)
        self.assertNotIn("VM_HOST", parsed)
        self.assertNotIn("VM_USER", parsed)


if __name__ == "__main__":
    unittest.main()
