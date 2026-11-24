"""Run from repo root: python3 -m unittest deploy._lib.tests.test_orchestrator_packaging_image_build_skipped_when_rev_unchanged

orchestrator-packaging: a re-run of update.yml with no change to the
orchestrator's build inputs (crates/, Cargo.toml, Cargo.lock) keeps the
`debian-bookworm-<source-rev>` tag, so podman build/save are skipped by their
`creates:` guard on the cached archive, the guest copy is a checksum no-op that
notifies no load, and the summary reports `action=reused`.

The tag stability is exercised for real against a throwaway git repo through
deploy/_lib/source_rev.py with the production pathspecs read from the role's
vars file. The Ansible wiring is asserted as text (the gate's bare python3 has
neither PyYAML nor jinja2), matching the other deploy tests. No playbook is run.
"""

from __future__ import annotations

import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from deploy._lib import source_rev


REPO_ROOT = Path(__file__).resolve().parents[3]
ROLE = REPO_ROOT / "deploy/ansible/roles/image_delivery"
IMAGE_TASKS = ROLE / "tasks/main.yml"
IMAGE_HANDLERS = ROLE / "handlers/main.yml"
IMAGE_VARS = ROLE / "vars/main.yml"
GROUP_ALL = REPO_ROOT / "deploy/ansible/inventory/group_vars/all.yml"

CACHED_ARCHIVE = (
    '"{{ playbook_dir }}/../../.cache/radiobox/images/'
    'radiobox-orchestrator-{{ orchestrator_image_tag }}.tar"'
)


def task_blocks(text: str) -> dict[str, str]:
    """Map each top-level `- name:` task to its block text."""
    blocks: dict[str, str] = {}
    for part in re.split(r"^- name: ", text, flags=re.M)[1:]:
        name, _, body = part.partition("\n")
        blocks[name.strip()] = body
    return blocks


def orchestrator_pathspecs() -> list[str]:
    """The orchestrator entry of image_service_paths in the role's vars."""
    text = IMAGE_VARS.read_text()
    block = re.search(r"^  orchestrator:\n((?:    - .*\n)+)", text, re.M)
    assert block, "orchestrator entry missing from image_service_paths"
    return re.findall(r'^    - "([^"]+)"', block.group(1), re.M)


def _git(cwd: Path, *argv: str) -> None:
    subprocess.run(["git", *argv], cwd=cwd, check=True, capture_output=True)


class OrchestratorImageBuildSkippedWhenRevUnchangedTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)

    def _commit(self, rel: str, text: str, message: str) -> None:
        path = self.tmp / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        _git(self.tmp, "add", "-A")
        _git(self.tmp, "commit", "-q", "-m", message)

    def _orchestrator_rev(self) -> dict:
        resolved = source_rev.resolve(
            self.tmp, {"orchestrator": orchestrator_pathspecs()}
        )
        return resolved["services"]["orchestrator"]

    # spec: orchestrator-packaging/image-build-is-skipped-when-the-orchestrator-source-revision-is-unchanged
    def test_unchanged_orchestrator_inputs_skip_build_and_save_and_report_reused(self):
        # WHEN: two runs with no change to crates/, Cargo.toml, Cargo.lock
        # between them resolve the same clean source rev, so the tag is
        # unchanged (commits elsewhere in the repo do not move it).
        self.assertEqual(orchestrator_pathspecs(), ["crates/", "Cargo.toml", "Cargo.lock"])
        _git(self.tmp, "init", "-q")
        _git(self.tmp, "config", "user.email", "t@example.invalid")
        _git(self.tmp, "config", "user.name", "t")
        self._commit("crates/radiobox-orchestrator/src/main.rs", "fn main() {}\n", "orch")
        self._commit("Cargo.lock", "# lock\n", "lock")
        first = self._orchestrator_rev()
        self._commit("resolver/index.ts", "x\n", "unrelated")
        second = self._orchestrator_rev()
        self.assertEqual(first, second)
        self.assertFalse(second["dirty"])

        group_all = GROUP_ALL.read_text()
        self.assertRegex(
            group_all,
            r'(?m)^orchestrator_image_tag: "debian-bookworm-\{\{ orchestrator_source_rev \}\}"$',
        )
        tasks_text = IMAGE_TASKS.read_text()
        rev_line = re.search(r"(?m)^\s*orchestrator_source_rev:.*$", tasks_text)
        self.assertIsNotNone(rev_line)
        self.assertIn("_service_rev_map['orchestrator'].commit", rev_line.group(0))
        self.assertIn("if _service_rev_map['orchestrator'].dirty else ''", rev_line.group(0))

        # THEN: podman build and podman save are both guarded by the cached
        # archive for that tag, so neither runs when it already exists.
        tasks = task_blocks(tasks_text)
        build = tasks["Build orchestrator image (arm64)"]
        save = tasks["Export orchestrator image archive"]
        self.assertIn("podman build", build)
        self.assertIn("podman save -o", save)
        for block in (build, save):
            self.assertIn(f"creates: {CACHED_ARCHIVE}", block)
            self.assertIn("delegate_to: localhost", block)

        # AND: the guest copy is a checksum-compared copy to a tag-keyed path
        # (unchanged when the archive is identical) and the load is a handler
        # notified only by that copy changing, so it is not reloaded.
        copy = tasks["Copy orchestrator image archive to target (skipped if unchanged)"]
        self.assertIn("ansible.builtin.copy:", copy)
        self.assertIn(f"src: {CACHED_ARCHIVE}", copy)
        self.assertIn(
            'dest: "/var/cache/radiobox/images/radiobox-orchestrator-{{ orchestrator_image_tag }}.tar"',
            copy,
        )
        self.assertIn("register: _copy_orchestrator", copy)
        self.assertIn('notify: "load orchestrator image"', copy)
        loads = [
            name for name, body in tasks.items() if "podman load" in body and "orchestrator" in body
        ]
        self.assertEqual(loads, [], "orchestrator load must not run as an unconditional task")
        handlers = task_blocks(IMAGE_HANDLERS.read_text())
        self.assertIn("podman load -i", handlers["load orchestrator image"])

        # AND: the summary logs `orchestrator tag=<tag> action=reused` when
        # the copy did not change.
        summary = tasks["Image delivery summary"]
        self.assertIn(
            "orchestrator tag={{ orchestrator_image_tag }} "
            "action={{ 'built' if _copy_orchestrator.changed else 'reused' }}",
            summary,
        )


if __name__ == "__main__":
    unittest.main()
