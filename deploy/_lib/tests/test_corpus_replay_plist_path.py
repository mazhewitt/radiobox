"""Run from repo root: python3 -m unittest deploy._lib.tests.test_corpus_replay_plist_path

Guards the nightly corpus-replay LaunchDaemon
(.scratch/corpus-replay-per-quant-ci-gating unit 2): PATH exported inside the
login-shell one-liner (launchd never sources ~/.zprofile, see
test_turn_audit_plist_path.py), valid plist XML, scheduled ~30 min after the
turn audit, and pushing to the same Loki. Dependency-free text assertions.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
PLIST = (
    REPO_ROOT
    / "deploy/ansible/roles/macstudio_corpus_replay/templates/co.radiobox.corpus-replay.plist.j2"
)
GROUP_VARS = REPO_ROOT / "deploy/ansible/inventory/group_vars/mac_studios.yml"
PLAYBOOK = REPO_ROOT / "deploy/ansible/macstudio.yml"
INSTALL_TASKS = REPO_ROOT / "deploy/ansible/roles/macstudio_corpus_replay/tasks/install_package.yml"


def var(name: str) -> str:
    m = re.search(rf"^{name}: (.+)$", GROUP_VARS.read_text(), re.M)
    assert m, f"{name} not in mac_studios.yml"
    return m.group(1).strip().strip('"')


class CorpusReplayPlistTests(unittest.TestCase):
    def setUp(self):
        self.plist = PLIST.read_text()
        m = re.search(r"<string>(/bin/sh</string>.*?)</array>", self.plist, re.S)
        self.assertIsNotNone(m, "plist ProgramArguments block not found")
        self.command = re.findall(r"<string>(.*?)</string>", m.group(1), re.S)[-1]

    def test_command_exports_path_before_running_the_binary(self):
        export = re.search(r'export PATH="\{\{ radiobox_corpus_replay_path_dir \}\}:\$PATH"', self.command)
        self.assertIsNotNone(export, self.command)
        self.assertLess(export.start(), self.command.index("{{ radiobox_corpus_replay_bin }}"))
        self.assertEqual(var("radiobox_corpus_replay_path_dir"), "/opt/homebrew/bin")

    def test_command_targets_prod_ollama_and_the_turn_audit_loki(self):
        self.assertIn('OLLAMA_BASE_URL="{{ radiobox_corpus_replay_ollama_url }}"', self.command)
        self.assertIn('RADIOBOX_VOICE_MODEL="{{ radiobox_corpus_replay_model }}"', self.command)
        self.assertIn("--loki-url {{ radiobox_corpus_replay_loki_url }}", self.command)
        self.assertEqual(var("radiobox_corpus_replay_loki_url"), "{{ radiobox_turn_audit_loki_url }}")

    def test_command_is_valid_plist_xml(self):
        self.assertNotRegex(self.command, r"&(?!amp;|lt;|gt;|quot;|apos;)")

    def test_scheduled_30_min_after_the_turn_audit_and_not_at_load(self):
        audit = int(var("radiobox_turn_audit_hour")) * 60 + int(var("radiobox_turn_audit_minute"))
        replay = int(var("radiobox_corpus_replay_hour")) * 60 + int(var("radiobox_corpus_replay_minute"))
        self.assertEqual(replay - audit, 30)
        self.assertIn("<integer>{{ radiobox_corpus_replay_hour }}</integer>", self.plist)
        self.assertIn("<integer>{{ radiobox_corpus_replay_minute }}</integer>", self.plist)
        self.assertRegex(self.plist, r"<key>RunAtLoad</key>\s*<false/>")

    def test_job_runs_as_root_so_macos_lets_it_reach_loki_on_the_lan(self):
        # macOS local-network privacy refuses LAN connections (EHOSTUNREACH) from a
        # freshly built, ad-hoc-signed binary run as a user; root daemons are
        # exempt. Found at the 2026-11-14 Studio deploy: the replay ran clean
        # but "loki push: error sending request". No UserName key = root.
        self.assertNotIn("<key>UserName</key>", self.plist)
        self.assertNotRegex(GROUP_VARS.read_text(), r"(?m)^radiobox_corpus_replay_user:")

    def test_root_run_binary_is_root_owned_in_a_root_owned_directory(self):
        # A root daemon must not execute a file a non-root user can replace.
        # Same place and ownership as the ASR server binary.
        self.assertEqual(var("radiobox_corpus_replay_bin"), "/usr/local/bin/radiobox-corpus-replay")
        tasks = INSTALL_TASKS.read_text()
        install = re.search(r"- name: Install the corpus-replay binary\n(.*?)(?=\n- name:|\Z)", tasks, re.S)
        self.assertIsNotNone(install, tasks)
        self.assertRegex(install.group(1), r"(?m)^\s+owner: root$")
        self.assertRegex(install.group(1), r"(?m)^\s+group: wheel$")
        self.assertRegex(install.group(1), r'(?m)^\s+mode: "0755"$')
        self.assertNotIn("radiobox_corpus_replay_user", tasks)

    def test_role_is_wired_into_the_studio_playbook(self):
        self.assertRegex(PLAYBOOK.read_text(), r"(?m)^\s+- role: macstudio_corpus_replay$")


if __name__ == "__main__":
    unittest.main()
