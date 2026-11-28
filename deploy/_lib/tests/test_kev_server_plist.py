"""Run from repo root: python3 -m unittest deploy._lib.tests.test_kev_server_plist

Guards the Kev ranker LaunchDaemon on the Mac Studio
(openspec/changes/kev-ranker, design D7, tasks 1.2 and 1.3). The orchestrator's
band thresholds were cut on probabilities served at the checkpoint's fitted
temperature, by one pinned Kev commit and one pinned set of weights, so the
things asserted here are the things that would silently move those numbers.
Dependency-free text assertions, like test_corpus_replay_plist_path.py.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
ROLE = REPO_ROOT / "deploy/ansible/roles/macstudio_kev_server"
PLIST = ROLE / "templates/co.radiobox.kev-server.plist.j2"
GROUP_VARS = REPO_ROOT / "deploy/ansible/inventory/group_vars/mac_studios.yml"
# The port and temperature are shared with the orchestrator env (kev-ranker
# 6.3), so they live once in all.yml.
ALL_VARS = REPO_ROOT / "deploy/ansible/inventory/group_vars/all.yml"
SHARED = ("radiobox_kev_port", "radiobox_kev_temperature")
PLAYBOOK = REPO_ROOT / "deploy/ansible/macstudio.yml"


def var(name: str) -> str:
    path = ALL_VARS if name in SHARED else GROUP_VARS
    m = re.search(rf"^{name}: (.+)$", path.read_text(), re.M)
    assert m, f"{name} not in {path.name}"
    return m.group(1).strip().strip('"')


def tasks(name: str) -> str:
    return (ROLE / "tasks" / name).read_text()


class KevServerPlistTests(unittest.TestCase):
    def setUp(self):
        self.plist = PLIST.read_text()
        m = re.search(r"<key>ProgramArguments</key>\s*<array>(.*?)</array>", self.plist, re.S)
        self.assertIsNotNone(m, "plist ProgramArguments block not found")
        self.argv = re.findall(r"<string>(.*?)</string>", m.group(1), re.S)
        m = re.search(r"<key>EnvironmentVariables</key>\s*<dict>(.*?)</dict>", self.plist, re.S)
        self.assertIsNotNone(m, "plist EnvironmentVariables block not found")
        self.env = dict(re.findall(r"<key>(.*?)</key>\s*<string>(.*?)</string>", m.group(1), re.S))

    def test_runs_as_root(self):
        # Root daemons are exempt from macOS local-network privacy, which
        # refuses LAN traffic for a new ad-hoc-signed program run as a user.
        self.assertNotIn("<key>UserName</key>", self.plist)
        self.assertNotRegex(GROUP_VARS.read_text(), r"(?m)^radiobox_kev_user:")

    def test_runs_the_synced_interpreter_directly_with_no_shell_and_no_uv(self):
        # A login shell under launchd has no Homebrew PATH, so `uv run` would
        # need a PATH export, a HOME for its cache, and would re-check the
        # environment against the lock at every start. The role syncs the
        # environment once; the daemon runs its interpreter.
        self.assertEqual(self.argv[0], "{{ radiobox_kev_src_dir }}/.venv/bin/python")
        self.assertEqual(self.argv[1:3], ["-m", "kev.serve"])
        self.assertNotIn("/bin/sh", self.argv)
        self.assertNotIn("uv", " ".join(self.argv).split())
        self.assertRegex(
            self.plist,
            r"<key>WorkingDirectory</key>\s*<string>\{\{ radiobox_kev_src_dir \}\}</string>",
        )

    def test_serves_the_pinned_weights_on_all_interfaces_on_8009(self):
        self.assertEqual(
            self.argv[3:],
            [
                "--run",
                "{{ radiobox_kev_adapter_repo }}@{{ radiobox_kev_adapter_revision }}",
                "--host",
                "{{ radiobox_kev_bind_host }}",
                "--port",
                "{{ radiobox_kev_port }}",
            ],
        )
        self.assertEqual(var("radiobox_kev_bind_host"), "0.0.0.0")
        self.assertEqual(var("radiobox_kev_port"), "8009")
        self.assertEqual(var("radiobox_kev_adapter_repo"), "jaredpalmer/kev-4b")

    def test_weights_and_code_are_pinned_to_full_revisions(self):
        for name in (
            "radiobox_kev_commit",
            "radiobox_kev_adapter_revision",
            "radiobox_kev_base_revision",
        ):
            self.assertRegex(var(name), r"^[0-9a-f]{40}$", name)
        self.assertTrue(var("radiobox_kev_commit").startswith("0fe8fc97"))

    def test_serves_offline_from_a_fixed_hf_home(self):
        self.assertEqual(self.env.get("HF_HOME"), "{{ radiobox_kev_hf_home }}")
        self.assertEqual(self.env.get("HF_HUB_OFFLINE"), "1")

    def test_never_overrides_the_checkpoint_temperature_or_sets_an_api_key(self):
        # KEV_TEMPERATURE replaces the fitted 2.41 the bands were cut on.
        # KEV_API_KEY would make every orchestrator call a 401.
        self.assertNotIn("KEV_TEMPERATURE", self.plist)
        self.assertNotIn("KEV_API_KEY", self.plist)
        self.assertEqual(var("radiobox_kev_temperature"), "2.41")

    def test_starts_at_boot_and_is_kept_alive(self):
        self.assertRegex(self.plist, r"<key>RunAtLoad</key>\s*<true/>")
        self.assertRegex(self.plist, r"<key>KeepAlive</key>\s*<true/>")

    def test_everything_root_runs_lives_under_root_owned_directories(self):
        # /usr/local/radiobox belongs to the login user (the turn audit lives
        # there). A root daemon must not execute files that user can replace.
        for name in ("radiobox_kev_install_dir", "radiobox_kev_hf_home"):
            self.assertFalse(var(name).startswith("/usr/local/radiobox/"), name)
        install = tasks("install_source.yml")
        self.assertRegex(install, r"(?m)^\s+owner: root$")
        self.assertRegex(install, r"(?m)^\s+group: wheel$")

    def test_environment_is_synced_from_the_lock_with_the_serve_extra(self):
        self.assertRegex(tasks("install_source.yml"), r"sync --frozen --extra serve")
        self.assertIn('version: "{{ radiobox_kev_commit }}"', tasks("install_source.yml"))

    def test_health_check_reads_the_served_temperature(self):
        health = tasks("health_check.yml")
        self.assertIn("/v1/models", health)
        self.assertIn("radiobox_kev_temperature", health)
        self.assertIn("0.01", health)

    def test_role_is_its_own_play_in_the_studio_playbook(self):
        plays = re.split(r"(?m)^- name: ", PLAYBOOK.read_text())
        mine = [p for p in plays if re.search(r"(?m)^\s+- role: macstudio_kev_server$", p)]
        self.assertEqual(len(mine), 1)
        self.assertEqual(len(re.findall(r"(?m)^\s+- role: ", mine[0])), 1)


if __name__ == "__main__":
    unittest.main()
