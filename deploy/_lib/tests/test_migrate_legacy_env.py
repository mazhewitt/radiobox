"""Run from repo root: python3 -m unittest deploy._lib.tests.test_migrate_legacy_env"""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3]))

from deploy._lib import migrate_legacy_env  # noqa: E402


class BuildMigrationPlanTests(unittest.TestCase):
    def test_derives_wireguard_key_from_nordlynx_credentials(self):
        plan = migrate_legacy_env.build_migration_plan(
            {
                "NORDLYNX_CREDENTIALS": '{"nordlynx_private_key":"derived-key"}',
                "BBC_ID_EMAIL": "  alice@example.com  ",
                "BBC_ID_PASSWORD": "secret",
                "NORDVPN_ACCESS_TOKEN": "token-value",
            }
        )

        self.assertEqual(plan.encrypted_updates["gluetun_wireguard_private_key"], "derived-key")
        self.assertEqual(plan.encrypted_updates["bbc_id_email"], "alice@example.com")
        self.assertEqual(plan.encrypted_updates["bbc_id_password"], "secret")
        self.assertEqual(plan.encrypted_updates["nordvpn_access_token"], "token-value")

    def test_explicit_wireguard_key_wins_over_derived_one(self):
        plan = migrate_legacy_env.build_migration_plan(
            {
                "GLUETUN_WIREGUARD_PRIVATE_KEY": "direct-key",
                "NORDLYNX_CREDENTIALS": '{"nordlynx_private_key":"derived-key"}',
            }
        )

        self.assertEqual(plan.encrypted_updates["gluetun_wireguard_private_key"], "direct-key")

    def test_maps_current_inventory_overrides_and_skips_legacy_transport_keys(self):
        plan = migrate_legacy_env.build_migration_plan(
            {
                "PORT": "3100",
                "HOST": "127.0.0.1",
                "CDP_PORT": "9333",
                "STORAGE_STATE_PATH": "/tmp/state.json",
                "CHROMIUM_IMAGE_TAG": "chromium-tag",
                "RESOLVER_IMAGE_TAG": "resolver-tag",
                "ORCHESTRATOR_IMAGE_TAG": "orchestrator-tag",
                "PIPER_IMAGE_TAG": "piper-tag",
                "WAKEWORD_IMAGE_TAG": "wakeword-tag",
                "GLUETUN_VPN_COUNTRIES": "United Kingdom",
                "GLUETUN_FIREWALL": "on",
                "GLUETUN_FIREWALL_INPUT_PORTS": "9222,3000",
                "NORDVPN_CONNECT_GROUP": "uk",
                "OLLAMA_BASE_URL": "http://192.168.64.1:11434",
                "RESOLVER_URL_FOR_ORCHESTRATOR": "http://127.0.0.1:3000",
                "RADIOBOX_WAKE_ENABLED": "true",
                "RADIOBOX_WAKE_CAPTURE_DEVICE": "hw:0,0",
                "RESOLVER_URL": "http://127.0.0.1:3000",
                "VM_HOST": "192.168.64.5",
            }
        )

        self.assertEqual(
            plan.host_updates,
            {
                "resolver_port": "3100",
                "resolver_host": "127.0.0.1",
                "bbc_cdp_port": "9333",
                "resolver_storage_state_path": "/tmp/state.json",
                "chromium_image_tag": "chromium-tag",
                "resolver_image_tag": "resolver-tag",
                "orchestrator_image_tag": "orchestrator-tag",
                "piper_image_tag": "piper-tag",
                "wakeword_image_tag": "wakeword-tag",
                "gluetun_vpn_countries": "United Kingdom",
                "gluetun_firewall": "on",
                "gluetun_firewall_input_ports": "9222,3000",
                "nordvpn_connect_group": "uk",
                "ollama_base_url": "http://192.168.64.1:11434",
                "resolver_url_for_orchestrator": "http://127.0.0.1:3000",
                "wake_enabled": "true",
                "wake_capture_device": "hw:0,0",
            },
        )
        self.assertIn("RESOLVER_URL", plan.skipped_env_keys)
        self.assertIn("VM_HOST", plan.skipped_env_keys)

    def test_invalid_nordlynx_json_raises_clear_error(self):
        with self.assertRaisesRegex(ValueError, "NORDLYNX_CREDENTIALS"):
            migrate_legacy_env.build_migration_plan(
                {"NORDLYNX_CREDENTIALS": "not-json"}
            )


class UpdateYamlFileTests(unittest.TestCase):
    def test_updates_existing_scalar_and_appends_missing_one(self):
        with tempfile.TemporaryDirectory() as tmpdir:
            path = Path(tmpdir) / "radiobox-lima.yml"
            path.write_text(
                "---\n"
                "# comment\n"
                'ollama_base_url: "http://REPLACE_WITH_OLLAMA_LAN_IP:11434"\n'
            )

            migrate_legacy_env.update_top_level_scalar_file(
                path,
                {
                    "ollama_base_url": "http://192.168.64.1:11434",
                    "wake_enabled": "true",
                },
            )

            self.assertEqual(
                path.read_text(),
                "---\n"
                "# comment\n"
                'ollama_base_url: "http://192.168.64.1:11434"\n'
                'wake_enabled: "true"\n',
            )


class ApplySopsUpdatesTests(unittest.TestCase):
    def test_uses_value_stdin_to_avoid_leaking_secrets(self):
        calls: list[tuple[list[str], str]] = []

        def fake_run(command: list[str], stdin_text: str) -> None:
            calls.append((command, stdin_text))

        migrate_legacy_env.apply_sops_updates(
            Path("deploy/ansible/inventory/group_vars/laptop_vms.sops.yml"),
            {
                "bbc_id_email": "alice@example.com",
                "bbc_id_password": "secret",
            },
            run_command=fake_run,
        )

        self.assertEqual(len(calls), 2)
        first_command, first_stdin = calls[0]
        self.assertEqual(first_command[:3], ["sops", "-i", "set"])
        self.assertIn("--value-stdin", first_command)
        self.assertEqual(first_command[-1], '["bbc_id_email"]')
        self.assertEqual(first_stdin, '"alice@example.com"')


if __name__ == "__main__":
    unittest.main()