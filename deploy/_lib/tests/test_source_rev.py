"""Run from repo root: python3 -m unittest deploy._lib.tests.test_source_rev

Guards the VCS-aware per-service revision resolution used by the
`image_delivery` role (jj-ansible-deploy-compat/01).

Two properties matter here and both are safety properties, not conveniences:

1. **A jj-workspace checkout must resolve revs.** `jj workspace add` creates a
   checkout with only `.jj` — no `.git`. The documented hotfix procedure in
   CLAUDE.md ("create a clean jj workspace off main, fix there, deploy from
   there") therefore died on `fatal: not a git repository` before this module
   existed.

2. **Failure must stay hard.** The dirty flag is the cache-invalidation
   mechanism: clean → bare `<sha>` tag → the role's `creates:` guards skip the
   rebuild and re-transfer. A lenient/defaulted dirty flag would tag a dirty
   hotfix tree as clean and silently ship the *previously built* image while
   reporting success. Every backend error must raise.

Kept dependency-free (stdlib only) to match the other deploy tests run via
`python3 -m unittest discover`.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from deploy._lib import source_rev


REPO_ROOT = Path(__file__).resolve().parents[3]

# The real map the role feeds in. Kept here as a literal (not parsed from
# vars/main.yml) so the translation is exercised against production pathspecs
# without pulling in a YAML dependency.
REAL_SERVICE_PATHS = {
    "chromium": ["resolver/chromium/"],
    "resolver": ["resolver/", ":(exclude)resolver/chromium/"],
    "orchestrator": ["crates/", "Cargo.toml", "Cargo.lock"],
    "piper": ["tts/"],
    "wakeword": ["satellite/", "sounds/canned/", "sounds/chimes/"],
    "whatsapp": ["deploy/whatsapp/"],
    "pipewire": ["pipewire/"],
    "airplay": ["airplay/"],
}


def _run(cwd: Path, *argv: str) -> None:
    subprocess.run(argv, cwd=cwd, check=True, capture_output=True)


def _write(root: Path, rel: str, text: str) -> None:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


class PathspecTranslationTests(unittest.TestCase):
    """git pathspec list -> jj fileset expression."""

    def test_single_include(self):
        self.assertEqual(
            source_rev.pathspecs_to_fileset(["tts/"]),
            '"tts/"',
        )

    def test_multiple_includes_are_unioned(self):
        self.assertEqual(
            source_rev.pathspecs_to_fileset(["crates/", "Cargo.toml", "Cargo.lock"]),
            '"crates/" | "Cargo.toml" | "Cargo.lock"',
        )

    def test_exclude_pathspec_becomes_difference(self):
        self.assertEqual(
            source_rev.pathspecs_to_fileset(["resolver/", ":(exclude)resolver/chromium/"]),
            '("resolver/") ~ ("resolver/chromium/")',
        )

    def test_multiple_excludes_are_unioned_before_subtraction(self):
        self.assertEqual(
            source_rev.pathspecs_to_fileset(
                ["a/", ":(exclude)a/b/", ":(exclude)a/c/"]
            ),
            '("a/") ~ ("a/b/" | "a/c/")',
        )

    def test_all_excluded_is_rejected(self):
        # No include terms means "match nothing", which would silently resolve
        # to the HEAD fallback. That is a map authoring bug, not a valid state.
        with self.assertRaises(source_rev.VcsError):
            source_rev.pathspecs_to_fileset([":(exclude)a/"])

    def test_unknown_magic_pathspec_is_rejected(self):
        # Silently passing `:(glob)` or `:!x` through as a literal filename
        # would match nothing and fall back to HEAD — a wrong-but-plausible tag.
        with self.assertRaises(source_rev.VcsError):
            source_rev.pathspecs_to_fileset([":(glob)a/**"])

    def test_real_map_translates_without_error(self):
        for service, specs in REAL_SERVICE_PATHS.items():
            with self.subTest(service=service):
                self.assertTrue(source_rev.pathspecs_to_fileset(specs))


class VcsDetectionTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)

    def test_colocated_checkout_prefers_git(self):
        (self.tmp / ".git").mkdir()
        (self.tmp / ".jj").mkdir()
        self.assertEqual(source_rev.detect_vcs(self.tmp), "git")

    def test_git_only_checkout(self):
        (self.tmp / ".git").mkdir()
        self.assertEqual(source_rev.detect_vcs(self.tmp), "git")

    def test_jj_workspace_without_git(self):
        (self.tmp / ".jj").mkdir()
        self.assertEqual(source_rev.detect_vcs(self.tmp), "jj")

    def test_git_file_pointer_counts_as_git(self):
        # `git worktree add` writes a .git *file*, not a directory.
        (self.tmp / ".git").write_text("gitdir: /somewhere/else\n")
        self.assertEqual(source_rev.detect_vcs(self.tmp), "git")

    def test_no_vcs_raises_rather_than_walking_up(self):
        # git walks *up* from chdir; a checkout nested inside an unrelated git
        # repo would otherwise resolve to that repo and compute plausible but
        # wrong tags. Detection is pinned to the repo root itself.
        nested = self.tmp / "nested"
        nested.mkdir()
        (self.tmp / ".git").mkdir()
        with self.assertRaises(source_rev.VcsError):
            source_rev.detect_vcs(nested)


class _RepoFixture(unittest.TestCase):
    """Builds a real repo with a known per-service commit history."""

    def build_git_repo(self) -> Path:
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root, ignore_errors=True)
        env = {
            **os.environ,
            "GIT_AUTHOR_NAME": "t",
            "GIT_AUTHOR_EMAIL": "t@example.com",
            "GIT_COMMITTER_NAME": "t",
            "GIT_COMMITTER_EMAIL": "t@example.com",
        }
        subprocess.run(
            ["git", "init", "-q", "-b", "main", "."],
            cwd=root, check=True, capture_output=True, env=env,
        )

        def commit(message: str, files: dict[str, str]) -> None:
            for rel, text in files.items():
                _write(root, rel, text)
            subprocess.run(["git", "add", "-A"], cwd=root, check=True,
                           capture_output=True, env=env)
            subprocess.run(["git", "commit", "-q", "-m", message], cwd=root,
                           check=True, capture_output=True, env=env)

        commit("base", {"tts/Containerfile": "1\n",
                        "resolver/index.ts": "1\n",
                        "resolver/chromium/Containerfile": "1\n"})
        commit("touch chromium only", {"resolver/chromium/Containerfile": "2\n"})
        commit("touch resolver only", {"resolver/index.ts": "2\n"})
        return root


class GitBackendTests(_RepoFixture):
    def test_resolves_per_service_last_touch_and_clean_state(self):
        root = self.build_git_repo()
        result = source_rev.resolve(root, REAL_SERVICE_PATHS)

        self.assertEqual(result["vcs"], "git")
        self.assertRegex(result["head"], r"^[0-9a-f]{7,}$")

        # The chromium exclude is the point of the map: a chromium-only commit
        # must NOT be the resolver's last-touch commit.
        self.assertNotEqual(
            result["services"]["resolver"]["commit"],
            result["services"]["chromium"]["commit"],
        )
        self.assertEqual(result["services"]["resolver"]["commit"], result["head"])

        for service in REAL_SERVICE_PATHS:
            self.assertFalse(result["services"][service]["dirty"], service)

    def test_untouched_service_reports_empty_commit_for_head_fallback(self):
        root = self.build_git_repo()
        result = source_rev.resolve(root, REAL_SERVICE_PATHS)
        # Nothing in the fixture touches airplay/.
        self.assertEqual(result["services"]["airplay"]["commit"], "")

    def test_dirty_worktree_flags_only_the_touched_service(self):
        root = self.build_git_repo()
        _write(root, "tts/Containerfile", "dirty\n")
        result = source_rev.resolve(root, REAL_SERVICE_PATHS)

        self.assertTrue(result["services"]["piper"]["dirty"])
        self.assertFalse(result["services"]["resolver"]["dirty"])

    def test_untracked_file_counts_as_dirty(self):
        # An untracked build input still changes the image; `git status
        # --porcelain` reports it and jj auto-tracks it. Both must agree.
        root = self.build_git_repo()
        _write(root, "tts/new_input.txt", "x\n")
        result = source_rev.resolve(root, REAL_SERVICE_PATHS)
        self.assertTrue(result["services"]["piper"]["dirty"])

    def test_vcs_failure_raises_rather_than_defaulting_clean(self):
        # Cache-invalidation safety: a swallowed error must never present as
        # "clean" and reuse a stale image.
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root, ignore_errors=True)
        (root / ".git").mkdir()  # detects as git, but is not a real repo
        with self.assertRaises(source_rev.VcsError):
            source_rev.resolve(root, {"piper": ["tts/"]})

    def test_short_shas_are_pinned_regardless_of_git_auto_abbreviation(self):
        # git widens `--short`/`%h` on its own as a repo accumulates objects,
        # to keep abbreviations unambiguous. The jj backend pins to
        # SHORT_SHA_LEN, and the image-tag shape assertion in the
        # image_delivery role requires exactly that many hex chars — so an
        # auto-widened git sha silently breaks every deploy once the repo
        # crosses the threshold. `core.abbrev` reproduces that growth
        # deterministically without needing a repo of the real size.
        root = self.build_git_repo()
        subprocess.run(["git", "config", "core.abbrev", "12"],
                       cwd=root, check=True, capture_output=True)
        result = source_rev.resolve(root, REAL_SERVICE_PATHS)

        n = source_rev.SHORT_SHA_LEN
        self.assertEqual(len(result["head"]), n, result["head"])
        self.assertEqual(
            len(result["services"]["resolver"]["commit"]), n,
            result["services"]["resolver"]["commit"],
        )


@unittest.skipUnless(shutil.which("jj"), "jj not installed")
class JjBackendEquivalenceTests(_RepoFixture):
    """The jj backend must agree with the git backend on the same history."""

    def colocate(self, root: Path) -> None:
        subprocess.run(["jj", "git", "init", "--colocate"], cwd=root,
                       check=True, capture_output=True)

    @staticmethod
    def jj_colocates_workspaces() -> bool:
        """jj 0.47 (seen 2026-11-25) gives a workspace of a colocated repo its
        own Git worktree by default, so it has a `.git` file after all. Older
        jj has no such flag and never writes one."""
        out = subprocess.run(["jj", "workspace", "add", "--help"],
                             capture_output=True, text=True).stdout
        return "--no-colocate" in out

    def make_jj_workspace(self, root: Path, colocated: bool = False) -> Path:
        """A `jj workspace add` checkout. By default the layout with .jj and
        NO .git (every jj before 0.47, and `--no-colocate` since)."""
        self.colocate(root)
        ws = Path(tempfile.mkdtemp()) / "ws"
        self.addCleanup(shutil.rmtree, ws.parent, ignore_errors=True)
        flags = []
        if self.jj_colocates_workspaces():
            flags = ["--colocate"] if colocated else ["--no-colocate"]
        elif colocated:
            self.skipTest("this jj cannot colocate a workspace")
        subprocess.run(["jj", "workspace", "add", *flags, "--revision", "main", str(ws)],
                       cwd=root, check=True, capture_output=True)
        return ws

    def test_colocated_workspace_resolves_through_its_git_worktree(self):
        # The layout a deploy workspace gets from jj 0.47 on: `.git` is a file
        # pointing at a worktree of the main repo, so detect_vcs picks git.
        # The tags must be the same ones the main checkout computes.
        root = self.build_git_repo()
        expected = source_rev.resolve(root, REAL_SERVICE_PATHS)
        ws = self.make_jj_workspace(root, colocated=True)

        self.assertTrue((ws / ".git").is_file(), "fixture must be a colocated workspace")
        self.assertEqual(source_rev.detect_vcs(ws), "git")

        actual = source_rev.resolve(ws, REAL_SERVICE_PATHS)
        self.assertEqual(actual["head"], expected["head"])
        for service in REAL_SERVICE_PATHS:
            with self.subTest(service=service):
                self.assertEqual(
                    actual["services"][service]["commit"],
                    expected["services"][service]["commit"],
                )
                self.assertFalse(actual["services"][service]["dirty"])

        _write(ws, "tts/Containerfile", "dirty\n")
        dirty = source_rev.resolve(ws, REAL_SERVICE_PATHS)
        self.assertTrue(dirty["services"]["piper"]["dirty"])
        self.assertFalse(dirty["services"]["resolver"]["dirty"])

    def test_workspace_has_no_git_and_still_resolves(self):
        root = self.build_git_repo()
        expected = source_rev.resolve(root, REAL_SERVICE_PATHS)
        ws = self.make_jj_workspace(root)

        self.assertFalse((ws / ".git").exists(), "fixture must reproduce the bug")
        self.assertEqual(source_rev.detect_vcs(ws), "jj")

        actual = source_rev.resolve(ws, REAL_SERVICE_PATHS)
        self.assertEqual(actual["vcs"], "jj")
        self.assertEqual(actual["head"], expected["head"])
        for service in REAL_SERVICE_PATHS:
            with self.subTest(service=service):
                self.assertEqual(
                    actual["services"][service]["commit"],
                    expected["services"][service]["commit"],
                )
                self.assertFalse(actual["services"][service]["dirty"])

    def test_workspace_dirty_flag_matches_git_semantics(self):
        root = self.build_git_repo()
        ws = self.make_jj_workspace(root)
        _write(ws, "tts/Containerfile", "dirty\n")

        result = source_rev.resolve(ws, REAL_SERVICE_PATHS)
        self.assertTrue(result["services"]["piper"]["dirty"])
        self.assertFalse(result["services"]["resolver"]["dirty"])

    def test_workspace_untracked_file_counts_as_dirty(self):
        root = self.build_git_repo()
        ws = self.make_jj_workspace(root)
        _write(ws, "tts/new_input.txt", "x\n")

        result = source_rev.resolve(ws, REAL_SERVICE_PATHS)
        self.assertTrue(result["services"]["piper"]["dirty"])

    def test_head_is_the_parent_commit_not_the_working_copy(self):
        # In jj the working copy is itself a commit; the git-HEAD equivalent is
        # its parent. Using @ would produce a sha git has never seen.
        root = self.build_git_repo()
        expected_head = source_rev.resolve(root, REAL_SERVICE_PATHS)["head"]
        ws = self.make_jj_workspace(root)
        _write(ws, "tts/Containerfile", "dirty\n")

        self.assertEqual(
            source_rev.resolve(ws, REAL_SERVICE_PATHS)["head"], expected_head
        )


class CliTests(_RepoFixture):
    """The Ansible role invokes this as a subprocess and parses stdout JSON."""

    def test_emits_json_on_stdout(self):
        root = self.build_git_repo()
        proc = subprocess.run(
            ["python3", str(REPO_ROOT / "deploy/_lib/source_rev.py"),
             str(root), json.dumps(REAL_SERVICE_PATHS)],
            check=True, capture_output=True, text=True,
        )
        payload = json.loads(proc.stdout)
        self.assertEqual(payload["vcs"], "git")
        self.assertIn("piper", payload["services"])
        self.assertIs(payload["services"]["piper"]["dirty"], False)

    def test_exits_nonzero_when_vcs_is_unusable(self):
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root, ignore_errors=True)
        proc = subprocess.run(
            ["python3", str(REPO_ROOT / "deploy/_lib/source_rev.py"),
             str(root), json.dumps({"piper": ["tts/"]})],
            capture_output=True, text=True,
        )
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("jj", proc.stderr + proc.stdout)


class RoleWiringTests(unittest.TestCase):
    """Structural guard: the role must not shell out to bare git any more."""

    TASKS = REPO_ROOT / "deploy/ansible/roles/image_delivery/tasks/main.yml"

    def test_role_no_longer_calls_git_directly(self):
        text = self.TASKS.read_text()
        for forbidden in ("git rev-parse", "'git', 'log'", "'git', 'status'"):
            self.assertNotIn(forbidden, text, forbidden)

    def test_role_invokes_source_rev_helper(self):
        self.assertIn("source_rev.py", self.TASKS.read_text())


if __name__ == "__main__":
    unittest.main()
