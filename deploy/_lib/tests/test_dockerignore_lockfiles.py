"""Guard: no ignore file hides a committed Cargo.lock from the image build that needs it.

Builds are read from the real `podman build` commands in
deploy/ansible/roles/image_delivery/tasks/main.yml (`-f`, `--ignorefile`, and
the context argument), not inferred from where ignore files sit: the
orchestrator image builds from the repo root with
`--ignorefile crates/radiobox-orchestrator/.dockerignore`.

The ignore file governing a build is resolved the way Podman does:
`--ignorefile` if given, else `<context>/.containerignore`, else
`<context>/.dockerignore`.

A build "needs" a lockfile when its Containerfile runs `cargo build` and a
tracked `Cargo.lock` sits at the root of its context (both builds use
`--locked`, so a hidden lockfile breaks the image).

Pattern subset implemented (NOT full Docker/Go filepath.Match semantics):
  - `#` comment lines and blank lines are ignored
  - exact name or exact relative path (`Cargo.lock`, `sub/Cargo.lock`)
  - fnmatch globs on the relative path (`*.lock`, `Cargo.*`)
  - leading `**/` (`**/Cargo.lock`) and a leading `/`
  - directory prefixes (`sub/`, `sub`) excluding everything below them
  - `!` negation, last match wins
A `**` in the middle of a path is matched only via plain fnmatch and may pass
silently.

Lockfiles come from `git ls-files`; in a secondary jj workspace where git
returns nothing we fall back to walking the tree, and skip loudly if that
also finds nothing.
"""
import fnmatch
import os
import shlex
import subprocess
import sys
import tempfile
import unittest
from dataclasses import dataclass
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
PLAYBOOK = "deploy/ansible/roles/image_delivery/tasks/main.yml"
SKIP_DIRS = {"target", "node_modules", ".git", ".jj"}


def _matches(pattern: str, relpath: str) -> bool:
    pattern = pattern.strip("/")
    if pattern.startswith("**/"):
        rest = pattern[3:]
        parts = relpath.split("/")
        return any(_matches(rest, "/".join(parts[i:])) for i in range(len(parts)))
    if fnmatch.fnmatchcase(relpath, pattern):
        return True
    # directory prefix: pattern matches a leading directory of relpath
    parts = relpath.split("/")
    return any(fnmatch.fnmatchcase("/".join(parts[:i]), pattern) for i in range(1, len(parts)))


def excluded(pattern_lines, relpath: str) -> bool:
    result = False
    for line in pattern_lines:
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        negate = line.startswith("!")
        pat = line[1:].strip() if negate else line
        if pat and _matches(pat, relpath):
            result = not negate
    return result


@dataclass(frozen=True)
class Build:
    containerfile: str
    context: str
    ignorefile: str | None


def parse_builds(playbook_text: str) -> list[Build]:
    """Extract every `podman build` command (up to its task's `args:`)."""
    builds = []
    for chunk in playbook_text.split("podman build")[1:]:
        cmd = chunk.split("\n  args:")[0].strip().rstrip("'")
        tokens = shlex.split(cmd)
        containerfile = ignorefile = None
        positional = []
        i = 0
        while i < len(tokens):
            tok = tokens[i]
            if tok in ("-f", "--file", "--ignorefile", "-t", "--tag", "--build-arg"):
                val = tokens[i + 1]
                if tok in ("-f", "--file"):
                    containerfile = val
                elif tok == "--ignorefile":
                    ignorefile = val
                i += 2
                continue
            if not tok.startswith("-"):
                positional.append(tok)
            i += 1
        if containerfile and positional:
            builds.append(Build(containerfile, positional[-1].rstrip("/") or ".", ignorefile))
    return builds


def governing_ignorefile(root: Path, build: Build) -> str | None:
    if build.ignorefile:
        return build.ignorefile
    for name in (".containerignore", ".dockerignore"):
        candidate = Path(build.context, name)
        if (root / candidate).is_file():
            return candidate.as_posix()
    return None


def find_lockfiles(root) -> list[str]:
    try:
        proc = subprocess.run(
            ["git", "ls-files", "*Cargo.lock"], cwd=root,
            capture_output=True, text=True, check=False, timeout=30,
        )
        # A non-zero exit is deliberately not fatal: a secondary jj workspace
        # (or a non-git dir) has no usable git index, so we fall back to a
        # tree walk below and say why on stderr.
        out = proc.stdout if proc.returncode == 0 else ""
        if proc.returncode != 0:
            print(f"git ls-files failed ({proc.returncode}): {proc.stderr.strip()}; "
                  "falling back to tree walk", file=sys.stderr)
    except (OSError, subprocess.TimeoutExpired) as exc:
        print(f"git ls-files unavailable ({exc}); falling back to tree walk", file=sys.stderr)
        out = ""
    files = [line for line in out.splitlines() if line.endswith("Cargo.lock")]
    if files:
        return files
    found = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if d not in SKIP_DIRS]
        if "Cargo.lock" in filenames:
            found.append(Path(os.path.relpath(os.path.join(dirpath, "Cargo.lock"), root)).as_posix())
    return sorted(found)


def check(root, lockfiles) -> tuple[list[tuple[str, str]], list[str]]:
    """Return ((lockfile, ignorefile) pairs checked, violation messages)."""
    root = Path(root)
    tracked = set(lockfiles)
    checked, bad = [], []
    for build in parse_builds((root / PLAYBOOK).read_text()):
        if "cargo build" not in (root / build.containerfile).read_text():
            continue
        lock = Path(build.context, "Cargo.lock").as_posix()
        if lock not in tracked:
            continue
        ignore = governing_ignorefile(root, build)
        if ignore is None:
            continue
        checked.append((lock, ignore))
        if excluded((root / ignore).read_text().splitlines(), "Cargo.lock"):
            bad.append(f"{ignore} excludes {lock} (build -f {build.containerfile} {build.context})")
    return checked, bad


class MatcherTest(unittest.TestCase):
    def test_patterns_that_exclude(self):
        for pat in ["Cargo.lock", "*.lock", "**/Cargo.lock", "/Cargo.lock", "Cargo.*"]:
            self.assertTrue(excluded([pat], "Cargo.lock"), pat)
        self.assertTrue(excluded(["sub/"], "sub/Cargo.lock"))
        self.assertTrue(excluded(["**/Cargo.lock"], "a/b/Cargo.lock"))

    def test_patterns_that_do_not_exclude(self):
        for pat in ["target", ".git", "*.rs.bk", "Cargo.toml", ""]:
            self.assertFalse(excluded([pat], "Cargo.lock"), pat)

    def test_comment_line_is_not_a_pattern(self):
        # As a pattern, `#*` would exclude the `#x/` directory prefix.
        self.assertFalse(excluded(["#*"], "#x/Cargo.lock"))

    def test_negation_last_match_wins(self):
        self.assertFalse(excluded(["*.lock", "!Cargo.lock"], "Cargo.lock"))
        self.assertTrue(excluded(["!Cargo.lock", "*.lock"], "Cargo.lock"))


FAKE_PLAYBOOK = """\
- name: Build root-context image
  ansible.builtin.command:
    cmd: >
      podman build --platform=linux/arm64
      --ignorefile svc/.dockerignore
      -t "localhost/svc:{{ tag }}"
      -f svc/Containerfile
      .
  args:
    chdir: x

- name: Build sub-context image
  ansible.builtin.command:
    cmd: >
      bash -lc 'podman build --platform=linux/arm64
      -t "localhost/tts:{{ tag }}"
      -f tts/Containerfile
      tts/'
  args:
    chdir: x
"""


class CheckTest(unittest.TestCase):
    def _fake_repo(self, d, svc_ignore="target/\n", tts_ignore="target\n", root_ignore=None):
        root = Path(d)
        (root / PLAYBOOK).parent.mkdir(parents=True)
        (root / PLAYBOOK).write_text(FAKE_PLAYBOOK)
        for sub, ignore in (("svc", svc_ignore), ("tts", tts_ignore)):
            (root / sub).mkdir()
            (root / sub / "Containerfile").write_text("RUN cargo build --release --locked\n")
            (root / sub / ".dockerignore").write_text(ignore)
        (root / "Cargo.lock").write_text("")
        (root / "tts" / "Cargo.lock").write_text("")
        if root_ignore is not None:
            (root / ".containerignore").write_text(root_ignore)
        return root

    def test_parse_builds_reads_file_context_and_ignorefile(self):
        self.assertEqual(parse_builds(FAKE_PLAYBOOK), [
            Build("svc/Containerfile", ".", "svc/.dockerignore"),
            Build("tts/Containerfile", "tts", None),
        ])

    def test_clean_fake_repo_checks_both_lockfiles(self):
        with tempfile.TemporaryDirectory() as d:
            root = self._fake_repo(d)
            checked, bad = check(root, ["Cargo.lock", "tts/Cargo.lock"])
            self.assertEqual(bad, [])
            self.assertEqual(checked, [("Cargo.lock", "svc/.dockerignore"),
                                       ("tts/Cargo.lock", "tts/.dockerignore")])

    def test_ignorefile_flag_hiding_root_lockfile_is_reported(self):
        with tempfile.TemporaryDirectory() as d:
            root = self._fake_repo(d, svc_ignore="target/\n*.lock\n")
            _, bad = check(root, ["Cargo.lock", "tts/Cargo.lock"])
            self.assertEqual(len(bad), 1)
            self.assertIn("svc/.dockerignore excludes Cargo.lock", bad[0])

    def test_context_dockerignore_hiding_lockfile_is_reported(self):
        with tempfile.TemporaryDirectory() as d:
            root = self._fake_repo(d, tts_ignore="target\nCargo.lock\n")
            _, bad = check(root, ["Cargo.lock", "tts/Cargo.lock"])
            self.assertEqual(len(bad), 1)
            self.assertIn("tts/.dockerignore excludes tts/Cargo.lock", bad[0])

    def test_containerignore_takes_precedence_over_dockerignore(self):
        with tempfile.TemporaryDirectory() as d:
            root = self._fake_repo(d)
            (root / "tts" / ".containerignore").write_text("Cargo.lock\n")
            _, bad = check(root, ["Cargo.lock", "tts/Cargo.lock"])
            self.assertEqual(len(bad), 1)
            self.assertIn("tts/.containerignore excludes tts/Cargo.lock", bad[0])

    def test_untracked_lockfile_is_not_checked(self):
        with tempfile.TemporaryDirectory() as d:
            root = self._fake_repo(d, tts_ignore="Cargo.lock\n")
            checked, bad = check(root, ["Cargo.lock"])
            self.assertEqual(bad, [])
            self.assertEqual(checked, [("Cargo.lock", "svc/.dockerignore")])

    def test_find_lockfiles_walks_tree_outside_git(self):
        with tempfile.TemporaryDirectory() as d:
            root = self._fake_repo(d)
            (root / "target").mkdir()
            (root / "target" / "Cargo.lock").write_text("")
            self.assertEqual(find_lockfiles(root), ["Cargo.lock", "tts/Cargo.lock"])


class RepoGuardTest(unittest.TestCase):
    def test_no_ignore_file_hides_a_committed_cargo_lock(self):
        lockfiles = find_lockfiles(REPO)
        if not lockfiles:
            self.skipTest(
                "!!! SKIPPED: no Cargo.lock found via git ls-files or tree walk "
                "(secondary jj workspace?) — ignore-file lockfile guard NOT run"
            )
        checked, bad = check(REPO, lockfiles)
        self.assertEqual(bad, [], "an ignore file hides a committed Cargo.lock "
                         "(builds use --locked): " + "; ".join(bad))
        # The guard must actually reach both Rust image builds.
        self.assertIn(("Cargo.lock", "crates/radiobox-orchestrator/.dockerignore"), checked)
        self.assertIn(("tts/Cargo.lock", "tts/.dockerignore"), checked)


if __name__ == "__main__":
    unittest.main()
