"""Run from repo root: python3 -m unittest deploy._lib.tests.test_pi_deployment_service_rev_dirty_and_whatsapp_tags

Proves the per-service image-tag rules of the `image_delivery` role that only
show up during a live deploy: dirty-suffix isolation, the HEAD fallback for a
service path first added in HEAD, and the whatsapp tag moving on a pin bump or
a dirty patch tree.

Two halves per scenario: the version-control facts come from running the real
`deploy/_lib/source_rev.py` against a throwaway git repo; the tag, epoch,
`creates:` guard and summary wiring are checked as text in the role, because
the gate's bare python3 has neither PyYAML nor jinja2. No playbook is run.
"""

from __future__ import annotations

import os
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
IMAGE_VARS = ROLE / "vars/main.yml"
GROUP_ALL = REPO_ROOT / "deploy/ansible/inventory/group_vars/all.yml"
UPSTREAM_PIN = REPO_ROOT / "deploy/whatsapp/upstream.yml"

SERVICE_PATHS = {
    "chromium": ["resolver/chromium/"],
    "resolver": ["resolver/", ":(exclude)resolver/chromium/"],
    "orchestrator": ["crates/", "Cargo.toml", "Cargo.lock"],
    "piper": ["tts/"],
    "wakeword": ["satellite/", "sounds/canned/", "sounds/chimes/"],
    "whatsapp": ["deploy/whatsapp/"],
    "pipewire": ["pipewire/"],
    "airplay": ["airplay/"],
}

# Service key in the rev map -> image tarball stem.
TARBALL_STEMS = {
    "chromium": "radiobox-bbc-chromium",
    "resolver": "radiobox-resolver",
    "orchestrator": "radiobox-orchestrator",
    "piper": "radiobox-piper",
    "wakeword": "radiobox-wakeword",
    "pipewire": "radiobox-pipewire",
    "airplay": "radiobox-airplay",
    "whatsapp": "radiobox-whatsapp",
}

BASE_FILES = {
    "resolver/chromium/Containerfile": "1\n",
    "resolver/index.ts": "1\n",
    "crates/main.rs": "1\n",
    "tts/Containerfile": "1\n",
    "satellite/wake.py": "1\n",
    "deploy/whatsapp/upstream.yml": 'whatsapp_bridge_commit_sha: "aaaaaaa1111"\n',
    "deploy/whatsapp/patches/radiobox_inbound.go": "package main\n",
    "pipewire/Containerfile": "1\n",
    "airplay/Containerfile": "1\n",
}


class _GitRepo:
    def __init__(self, test: unittest.TestCase) -> None:
        self.root = Path(tempfile.mkdtemp())
        test.addCleanup(shutil.rmtree, self.root, ignore_errors=True)
        self.env = {
            **os.environ,
            "GIT_AUTHOR_NAME": "t",
            "GIT_AUTHOR_EMAIL": "t@example.com",
            "GIT_COMMITTER_NAME": "t",
            "GIT_COMMITTER_EMAIL": "t@example.com",
        }
        self._git("init", "-q", "-b", "main", ".")

    def _git(self, *argv: str) -> str:
        return subprocess.run(
            ["git", *argv], cwd=self.root, check=True, capture_output=True,
            text=True, env=self.env,
        ).stdout.strip()

    def write(self, files: dict[str, str]) -> None:
        for rel, text in files.items():
            path = self.root / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)

    def commit(self, message: str, files: dict[str, str]) -> str:
        self.write(files)
        self._git("add", "-A")
        self._git("commit", "-q", "-m", message)
        return self.head()

    def head(self) -> str:
        return self._git("rev-parse", "--short=7", "HEAD")

    def resolve(self, paths: dict[str, list[str]] = SERVICE_PATHS) -> dict:
        return source_rev.resolve(self.root, paths)


def task_blocks(text: str) -> dict[str, str]:
    blocks: dict[str, str] = {}
    for part in re.split(r"^- name: ", text, flags=re.M)[1:]:
        name, _, body = part.partition("\n")
        blocks[name.strip()] = body
    return blocks


def source_rev_facts() -> dict[str, str]:
    """`<name>: "<jinja>"` lines of the `Set per-service source revs` task."""
    block = task_blocks(IMAGE_TASKS.read_text())["Set per-service source revs"]
    return dict(re.findall(r"^\s+(\w+): \"(.*)\"$", block, flags=re.M))


def group_var(name: str) -> str:
    match = re.search(rf'^{name}: "(.*)"$', GROUP_ALL.read_text(), flags=re.M)
    assert match, f"{name} not defined in group_vars/all.yml"
    return match.group(1)


class _RoleWiring(unittest.TestCase):
    def assert_epoch_is_uncached_pipe(self) -> None:
        block = task_blocks(IMAGE_TASKS.read_text())[
            "Compute deploy epoch (uncached; used for per-service dirty suffix)"
        ]
        self.assertIn(
            "_radiobox_deploy_epoch: \"{{ lookup('pipe', 'date +%s') }}\"", block
        )

    def assert_tarball_guarded_and_shipped_by_tag(self, service: str) -> None:
        tasks = IMAGE_TASKS.read_text()
        stem = TARBALL_STEMS[service]
        tarball = f"{stem}-{{{{ {service}_image_tag }}}}.tar"
        self.assertIn(
            f'creates: "{{{{ playbook_dir }}}}/../../.cache/radiobox/images/{tarball}"',
            tasks,
        )
        self.assertIn(f'dest: "/var/cache/radiobox/images/{tarball}"', tasks)

    def assert_summary_built_when_copied(self, service: str) -> None:
        block = task_blocks(IMAGE_TASKS.read_text())["Image delivery summary"]
        self.assertRegex(
            block,
            rf"\n\s+{service}\s+tag={{{{ {service}_image_tag }}}}\s+"
            rf"action={{{{ 'built' if _copy_{service}\.changed else 'reused' }}}}",
        )


class PerServiceDirtySuffixTests(_RoleWiring):
    # spec: pi-deployment/per-service-dirty-isolates-the-dirty-suffix
    def test_dirty_satellite_suffixes_only_wakeword_with_a_fresh_epoch(self):
        repo = _GitRepo(self)
        repo.commit("base", BASE_FILES)
        satellite_commit = repo.commit("touch satellite", {"satellite/wake.py": "2\n"})
        head = repo.commit("touch tts", {"tts/Containerfile": "2\n"})
        repo.write({"satellite/wake.py": "dirty\n"})

        first = repo.resolve()
        services = first["services"]
        self.assertEqual(services["wakeword"], {"commit": satellite_commit, "dirty": True})
        for name, rev in services.items():
            if name != "wakeword":
                self.assertFalse(rev["dirty"], name)
                self.assertRegex(rev["commit"], r"^[0-9a-f]{7}$", name)
        self.assertEqual(services["piper"]["commit"], head)

        # Same tree, next deploy: VCS facts identical, so only the epoch moves.
        self.assertEqual(repo.resolve(), first)

        facts = source_rev_facts()
        for name in ["chromium", "resolver", "orchestrator", "piper",
                     "wakeword", "pipewire", "airplay"]:
            self.assertEqual(
                facts[f"{name}_source_rev"],
                f"{{{{ (_service_rev_map['{name}'].commit | trim) or _head_short_sha }}}}"
                f"{{{{ '-dirty-' ~ _radiobox_deploy_epoch if "
                f"_service_rev_map['{name}'].dirty else '' }}}}",
            )
        self.assertIn("{{ wakeword_source_rev }}", group_var("wakeword_image_tag"))
        self.assert_epoch_is_uncached_pipe()


class FirstCommitFallsBackToHeadTests(_RoleWiring):
    # spec: pi-deployment/first-commit-on-a-new-service-path-falls-back-to-head
    def test_service_path_added_in_head_resolves_to_head_and_names_tarball(self):
        repo = _GitRepo(self)
        repo.commit("base", {k: v for k, v in BASE_FILES.items()
                             if not k.startswith("airplay/")})
        head = repo.commit("add airplay", {"airplay/Containerfile": "1\n"})

        services = repo.resolve()["services"]
        self.assertEqual(services["airplay"], {"commit": head, "dirty": False})

        # A path with no commit at all yields an empty commit, which the role
        # replaces with HEAD via `or _head_short_sha`.
        empty = repo.resolve({"airplay": ["no-such-dir/"]})
        self.assertEqual(empty["services"]["airplay"]["commit"], "")
        self.assertEqual(empty["head"], head)
        self.assertIn(
            "(_service_rev_map['airplay'].commit | trim) or _head_short_sha",
            source_rev_facts()["airplay_source_rev"],
        )
        self.assertIn("{{ airplay_source_rev }}", group_var("airplay_image_tag"))
        self.assert_tarball_guarded_and_shipped_by_tag("airplay")


class WhatsappTagTests(_RoleWiring):
    def assert_whatsapp_tag_template(self) -> None:
        self.assertEqual(
            group_var("whatsapp_image_tag"),
            "v0.2.0-{{ whatsapp_bridge_commit_sha[:7] }}-{{ whatsapp_local_rev }}"
            "{{ whatsapp_dirty_suffix | default('') }}",
        )
        facts = source_rev_facts()
        self.assertEqual(
            facts["whatsapp_local_rev"],
            "{{ (_service_rev_map['whatsapp'].commit | trim) or _head_short_sha }}",
        )
        self.assertEqual(
            facts["whatsapp_dirty_suffix"],
            "{{ '-dirty-' ~ _radiobox_deploy_epoch if "
            "_service_rev_map['whatsapp'].dirty else '' }}",
        )
        self.assert_tarball_guarded_and_shipped_by_tag("whatsapp")
        self.assert_summary_built_when_copied("whatsapp")

    # spec: pi-deployment/bumping-the-upstream-whatsapp-bridge-pin-changes-the-tag
    def test_bumping_the_bridge_pin_moves_both_tag_segments(self):
        repo = _GitRepo(self)
        commit_a = repo.commit("base", BASE_FILES)
        self.assertEqual(repo.resolve()["services"]["whatsapp"]["commit"], commit_a)
        bump = repo.commit(
            "bump bridge pin",
            {"deploy/whatsapp/upstream.yml": 'whatsapp_bridge_commit_sha: "bbbbbbb2222"\n'},
        )
        self.assertEqual(
            repo.resolve()["services"]["whatsapp"], {"commit": bump, "dirty": False}
        )

        # The pin the tag reads is loaded from the file whose commit moved.
        self.assertIn("deploy/whatsapp/", SERVICE_PATHS["whatsapp"])
        self.assertIn('  whatsapp:\n    - "deploy/whatsapp/"\n', IMAGE_VARS.read_text())
        self.assertRegex(UPSTREAM_PIN.read_text(),
                         r'(?m)^whatsapp_bridge_commit_sha: "[0-9a-f]{40}"$')
        load = task_blocks(IMAGE_TASKS.read_text())["Load whatsapp upstream bridge pin"]
        self.assertIn(
            'file: "{{ playbook_dir }}/../../deploy/whatsapp/upstream.yml"', load
        )
        self.assert_whatsapp_tag_template()

    # spec: pi-deployment/dirty-whatsapp-working-tree-still-busts-the-cache-each-deploy
    def test_dirty_patch_tree_is_flagged_on_every_deploy(self):
        repo = _GitRepo(self)
        last = repo.commit("base", BASE_FILES)
        repo.write({"deploy/whatsapp/patches/radiobox_inbound.go": "package main\n// wip\n"})

        first = repo.resolve()
        self.assertEqual(first["services"]["whatsapp"], {"commit": last, "dirty": True})
        self.assertEqual(repo.resolve(), first)
        self.assert_whatsapp_tag_template()
        self.assert_epoch_is_uncached_pipe()


if __name__ == "__main__":
    unittest.main()
