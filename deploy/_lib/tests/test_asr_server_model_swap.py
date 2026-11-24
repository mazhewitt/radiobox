"""Run from repo root: python3 -m unittest deploy._lib.tests.test_asr_server_model_swap

Guards the Mac Studio ASR model-swap path: changing the model URL + sha256 in
group_vars and re-running `make deploy-macstudio` must download the new
weights into the models dir, checksum-verify them (failing on mismatch),
point the LaunchDaemon's RADIOBOX_ASR_MODEL_PATH / RADIOBOX_ASR_MODEL_ID at
the new model, restart the daemon, and leave older model files on disk so a
rollback is a one-commit group_vars revert.

Dependency-free text assertions, matching the other deploy tests (neither
PyYAML nor jinja2 is available to the system python that runs this suite).
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
ROLE = REPO_ROOT / "deploy/ansible/roles/macstudio_asr_server"
GROUP_VARS = REPO_ROOT / "deploy/ansible/inventory/group_vars/mac_studios.yml"


def _task_block(text: str, name_fragment: str) -> str:
    """Return the YAML list item whose `- name:` line contains name_fragment."""
    items = re.split(r"(?m)^(?=- name:)", text)
    for item in items:
        first = item.splitlines()[0] if item else ""
        if first.startswith("- name:") and name_fragment in first:
            return item
    raise AssertionError(f"no task named like {name_fragment!r}")


class AsrServerModelSwapTests(unittest.TestCase):
    def setUp(self):
        self.group_vars = GROUP_VARS.read_text()
        self.install_model = (ROLE / "tasks/install_model.yml").read_text()
        self.plist = (ROLE / "templates/co.radiobox.asr-server.plist.j2").read_text()
        self.reload = (ROLE / "tasks/reload_service.yml").read_text()
        self.main = (ROLE / "tasks/main.yml").read_text()

    # spec: asr-server/model-swap-downloads-and-checksum-verifies-the-new-weights
    def test_model_swap_downloads_verifies_rewires_plist_restarts_and_keeps_old_weights(self):
        # WHEN: the model is driven entirely by group_vars URL + sha256.
        self.assertRegex(self.group_vars, r'(?m)^radiobox_asr_model_url: "https://\S+\.bin"$')
        self.assertRegex(self.group_vars, r'(?m)^radiobox_asr_model_sha256: "[0-9a-f]{64}"$')
        self.assertRegex(
            self.group_vars,
            r'(?m)^radiobox_asr_model_dir: "/usr/local/var/radiobox/models"$',
        )
        self.assertRegex(
            self.group_vars,
            r'(?m)^radiobox_asr_model_path: "\{\{ radiobox_asr_model_dir \}\}/\{\{ radiobox_asr_model_filename \}\}"$',
        )
        # main.yml runs model install, then plist, then reload, in that order.
        order = [
            self.main.index("install_model.yml"),
            self.main.index("install_plist.yml"),
            self.main.index("reload_service.yml"),
        ]
        self.assertEqual(order, sorted(order))

        # THEN: downloads the new .bin into the models dir, checksum-verified.
        download = _task_block(self.install_model, "Download the GGML weights")
        self.assertIn("ansible.builtin.get_url:", download)
        self.assertRegex(download, r'url: "\{\{ radiobox_asr_model_url \}\}"')
        self.assertRegex(download, r'dest: "\{\{ radiobox_asr_model_path \}\}"')
        # get_url with `checksum:` fails the task on a mismatch (fail fast).
        self.assertRegex(download, r'checksum: "sha256:\{\{ radiobox_asr_model_sha256 \}\}"')
        self.assertNotIn("ignore_errors", download)
        self.assertNotIn("failed_when", download)
        # A changed sha256 forces the download even if a file is present.
        self.assertRegex(
            download,
            r"when: not asr_model_stat\.stat\.exists or asr_model_stat\.stat\.checksum != radiobox_asr_model_sha256",
        )
        stat = _task_block(self.install_model, "Check whether the model file")
        self.assertIn("checksum_algorithm: sha256", stat)
        self.assertRegex(stat, r'path: "\{\{ radiobox_asr_model_path \}\}"')

        # AND: the LaunchDaemon env reflects the new model.
        self.assertRegex(
            self.plist,
            r"<key>RADIOBOX_ASR_MODEL_PATH</key>\s*<string>\{\{ radiobox_asr_model_path \}\}</string>",
        )
        self.assertRegex(
            self.plist,
            r"<key>RADIOBOX_ASR_MODEL_ID</key>\s*<string>\{\{ radiobox_asr_model_id \}\}</string>",
        )

        # AND: a new model restarts the daemon.
        self.assertRegex(
            self.install_model,
            r'radiobox_asr_model_changed: "\{\{ asr_model_download\.changed \| default\(false\) \}\}"',
        )
        for name, cmd in (
            ("Bootout the existing LaunchDaemon", "launchctl bootout system/{{ radiobox_asr_launchd_label }}"),
            ("Bootstrap the LaunchDaemon", "launchctl bootstrap system {{ radiobox_asr_launchd_plist_path }}"),
        ):
            task = _task_block(self.reload, name)
            self.assertIn(cmd, task)
            self.assertRegex(task, r"(?m)^  when:.*radiobox_asr_model_changed")
            self.assertRegex(task, r"(?m)^  when:.*radiobox_asr_plist_changed")

        # AND: prior model files are never garbage-collected by the role.
        for path in sorted((ROLE / "tasks").glob("*.yml")):
            text = path.read_text()
            self.assertNotRegex(text, r"state:\s*absent", f"{path.name} deletes files")
            self.assertNotRegex(text, r"\brm\s+-", f"{path.name} shells out to rm")
            self.assertNotIn("find:", text, f"{path.name} scans for files to prune")


if __name__ == "__main__":
    unittest.main()
