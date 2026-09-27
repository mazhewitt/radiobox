"""Run from repo root: python3 -m unittest deploy._lib.tests.test_ansible_sops_setup"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]


class AnsibleSopsSetupTests(unittest.TestCase):
    def test_ansible_cfg_enables_sops_vars_plugin(self):
        cfg = (REPO_ROOT / "deploy/ansible/ansible.cfg").read_text()
        self.assertRegex(
            cfg,
            r"(?m)^vars_plugins_enabled\s*=\s*host_group_vars\s*,\s*community\.sops\.sops\s*$",
        )
        self.assertRegex(
            cfg,
            r"(?m)^age_keyfile\s*=\s*~/.config/sops/age/keys\.txt\s*$",
        )

    def test_ansible_cfg_uses_supported_yaml_output_settings(self):
        cfg = (REPO_ROOT / "deploy/ansible/ansible.cfg").read_text()
        self.assertNotRegex(cfg, r"(?m)^stdout_callback\s*=\s*yaml\s*$")
        self.assertRegex(cfg, r"(?m)^stdout_callback\s*=\s*default\s*$")
        self.assertRegex(cfg, r"(?m)^result_format\s*=\s*yaml\s*$")

    def test_repo_has_collection_requirement_for_community_sops(self):
        requirements = (REPO_ROOT / "deploy/ansible/requirements.yml").read_text()
        self.assertIn("community.sops", requirements)

    def test_sops_config_uses_real_age_recipient(self):
        sops_config = (REPO_ROOT / ".sops.yaml").read_text()
        self.assertRegex(
            sops_config,
            r"path_regex:\s*deploy/ansible/inventory/\.\*\\\.sops\\\.ya\?ml\$",
        )
        self.assertNotIn("age1...", sops_config)

    def test_inventory_uses_encrypted_file_not_plaintext_scaffold(self):
        plaintext_scaffold = (
            REPO_ROOT / "deploy/ansible/inventory/group_vars/laptop_vms_unencrypted.yml"
        )
        encrypted_inventory = (
            REPO_ROOT / "deploy/ansible/inventory/group_vars/laptop_vms.sops.yml"
        )
        gitignore = (REPO_ROOT / ".gitignore").read_text()

        self.assertFalse(plaintext_scaffold.exists())
        self.assertTrue(encrypted_inventory.exists())
        self.assertIn("deploy/ansible/inventory/**/*_unencrypted.yml", gitignore)

    def test_image_delivery_localhost_tasks_do_not_become(self):
        role_tasks = (
            REPO_ROOT / "deploy/ansible/roles/image_delivery/tasks/main.yml"
        ).read_text()
        localhost_tasks = [
            section
            for section in role_tasks.split("\n- name: ")
            if "delegate_to: localhost" in section
        ]

        self.assertGreater(len(localhost_tasks), 0)
        for task in localhost_tasks:
            self.assertIn("become: false", task)

    def test_image_delivery_localhost_paths_are_rooted_at_repo(self):
        role_tasks = (
            REPO_ROOT / "deploy/ansible/roles/image_delivery/tasks/main.yml"
        ).read_text()

        self.assertIn("{{ playbook_dir }}/../../.cache/radiobox/images", role_tasks)
        self.assertIn('chdir: "{{ playbook_dir }}/../.."', role_tasks)
        self.assertNotIn('path: .cache/radiobox/images', role_tasks)

    def test_gluetun_role_tags_upstream_images_as_local_quadlet_image(self):
        role_tasks = (
            REPO_ROOT / "deploy/ansible/roles/gluetun_netns/tasks/main.yml"
        ).read_text()

        self.assertIn(
            'podman tag "{{ gluetun_primary_image }}" "{{ gluetun_local_image }}"',
            role_tasks,
        )
        self.assertIn(
            'podman tag "{{ gluetun_fallback_image }}" "{{ gluetun_local_image }}"',
            role_tasks,
        )
        self.assertIn("when: gluetun_pull is succeeded", role_tasks)
        self.assertIn(
            "when: gluetun_pull is failed and gluetun_fallback_pull is succeeded",
            role_tasks,
        )

    def test_image_delivery_archive_guards_do_not_force_changed(self):
        role_tasks = (
            REPO_ROOT / "deploy/ansible/roles/image_delivery/tasks/main.yml"
        ).read_text()

        self.assertIn("creates:", role_tasks)
        self.assertNotIn("changed_when: true", role_tasks)

    def test_health_check_roles_use_shell_for_pipeline_commands(self):
        service_tasks = (
            REPO_ROOT / "deploy/ansible/roles/service_lifecycle/tasks/main.yml"
        ).read_text()
        verification_tasks = (
            REPO_ROOT / "deploy/ansible/roles/verification/tasks/main.yml"
        ).read_text()

        self.assertNotIn(
            'ansible.builtin.command:\n    cmd: "podman logs radiobox-gluetun 2>&1 | grep -qF',
            service_tasks,
        )
        self.assertIn('ansible.builtin.shell:', service_tasks)
        self.assertNotIn(
            'ansible.builtin.command:\n    cmd: "podman logs radiobox-gluetun 2>&1 | grep -qF',
            verification_tasks,
        )
        self.assertIn('ansible.builtin.shell:', verification_tasks)

    def test_service_lifecycle_gluetun_readiness_uses_health_endpoint(self):
        service_tasks = (
            REPO_ROOT / "deploy/ansible/roles/service_lifecycle/tasks/main.yml"
        ).read_text()
        verification_tasks = (
            REPO_ROOT / "deploy/ansible/roles/verification/tasks/main.yml"
        ).read_text()

        self.assertIn("podman exec radiobox-gluetun", service_tasks)
        self.assertIn("http://127.0.0.1:9999", service_tasks)
        self.assertNotIn("ifconfig.co/country-iso", service_tasks)
        self.assertIn("podman exec radiobox-gluetun", verification_tasks)
        self.assertIn("http://127.0.0.1:9999", verification_tasks)
        self.assertNotIn("[ip getter] Public IP address is", verification_tasks)

    def test_laptop_vm_base_packages_include_systemd_resolved_for_fresh_guests(self):
        # laptop_vms inherits base_packages from all.yml (no group override;
        # pinned by test_group_vars_layering).
        group_vars = (
            REPO_ROOT / "deploy/ansible/inventory/group_vars/all.yml"
        ).read_text()

        self.assertIn("systemd-resolved", group_vars)

    def test_podman_systemd_configures_resolved_fallback_dns(self):
        tasks = (
            REPO_ROOT / "deploy/ansible/roles/podman_systemd/tasks/main.yml"
        ).read_text()

        self.assertIn("/etc/systemd/resolved.conf.d", tasks)
        self.assertIn("DNS=1.1.1.1 8.8.8.8", tasks)
        self.assertIn("FallbackDNS=1.0.0.1 8.8.4.4", tasks)
        self.assertIn("restarted", tasks)

    def test_base_packages_bootstraps_resolved_dns_before_apt_update(self):
        tasks = (
            REPO_ROOT / "deploy/ansible/roles/base_packages/tasks/main.yml"
        ).read_text()

        self.assertLess(
            tasks.index("/etc/systemd/resolved.conf.d"),
            tasks.index("Update apt cache"),
        )
        self.assertIn("DNS=1.1.1.1 8.8.8.8", tasks)
        self.assertIn("systemctl restart systemd-resolved", tasks)
        self.assertIn("failed_when: false", tasks)

    def test_wakeword_templates_and_tasks_use_provisioned_fixture_dir(self):
        wakeword_template = (
            REPO_ROOT
            / "deploy/ansible/roles/quadlet_install/templates/radiobox-wakeword.container.j2"
        ).read_text()
        wakeword_env_template = (
            REPO_ROOT / "deploy/ansible/roles/env_rendering/templates/wakeword.env.j2"
        ).read_text()
        env_rendering_tasks = (
            REPO_ROOT / "deploy/ansible/roles/env_rendering/tasks/main.yml"
        ).read_text()

        self.assertIn("Volume={{ fixture_dir }}:{{ fixture_dir }}:ro", wakeword_template)
        self.assertIn(
            "RADIOBOX_WAKE_FIXTURE_PATH={{ wake_fixture_path | default(fixture_dir + '/wake-play-radio4.wav') }}",
            wakeword_env_template,
        )
        self.assertIn(
            "RADIOBOX_WAKE_STOP_FIXTURE_PATH={{ wake_stop_fixture_path | default(fixture_dir + '/wake-stop.wav') }}",
            wakeword_env_template,
        )
        self.assertIn('path: "{{ fixture_dir }}"', env_rendering_tasks)
        self.assertIn("src: \"{{ playbook_dir }}/../../sounds/wake-play-radio4.wav\"", env_rendering_tasks)
        self.assertIn("dest: \"{{ wake_fixture_path | default(fixture_dir + '/wake-play-radio4.wav') }}\"", env_rendering_tasks)
        self.assertIn("src: \"{{ playbook_dir }}/../../sounds/wake-stop.wav\"", env_rendering_tasks)
        self.assertIn("dest: \"{{ wake_stop_fixture_path | default(fixture_dir + '/wake-stop.wav') }}\"", env_rendering_tasks)

    def test_env_rendering_uses_detected_audio_backend_for_service_envs(self):
        env_rendering_tasks = (
            REPO_ROOT / "deploy/ansible/roles/env_rendering/tasks/main.yml"
        ).read_text()
        resolver_template = (
            REPO_ROOT / "deploy/ansible/roles/env_rendering/templates/resolver.env.j2"
        ).read_text()
        piper_template = (
            REPO_ROOT / "deploy/ansible/roles/env_rendering/templates/piper.env.j2"
        ).read_text()

        self.assertIn("path: /dev/snd/controlC0", env_rendering_tasks)
        self.assertIn("_radiobox_audio_out", env_rendering_tasks)
        self.assertIn("RADIOBOX_AUDIO_OUT={{ _radiobox_audio_out }}", resolver_template)
        self.assertIn("RADIOBOX_TTS_AUDIO_OUT={{ _radiobox_audio_out }}", piper_template)

    def test_verification_role_runs_verify_script_from_control_machine(self):
        verification_tasks = (
            REPO_ROOT / "deploy/ansible/roles/verification/tasks/main.yml"
        ).read_text()

        self.assertNotIn("/tmp/radiobox-verify.sh", verification_tasks)
        self.assertIn("delegate_to: localhost", verification_tasks)
        self.assertIn("VM_HOST", verification_tasks)
        self.assertIn("VM_USER", verification_tasks)

    def test_verify_script_accepts_current_tier2_hls_live_radio_contract(self):
        verify_script = (REPO_ROOT / "deploy/satellite/verify.sh").read_text()

        self.assertIn(r"/bbc_radio_fourfm\\.m3u8$", verify_script)
        self.assertIn("UK Akamai HLS URL", verify_script)
        self.assertIn(r"/hls/uk/.+/aks/", verify_script)
        self.assertNotIn(r"/bbc_radio_fourfm\\.mpd$", verify_script)

    def test_wakeword_fixture_cleanup_is_best_effort_under_errexit(self):
        verify_script = (REPO_ROOT / "deploy/satellite/verify.sh").read_text()

        self.assertIn('best_effort_remote_stop_playback "http://127.0.0.1:3000" || true', verify_script)
        self.assertIn('set +e\n  return "$status"', verify_script)


if __name__ == "__main__":
    unittest.main()
