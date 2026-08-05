#!/usr/bin/env python3
"""VCS-aware per-service source revisions for the `image_delivery` role.

The role tags each service image with the commit that last touched that
service's build inputs, plus a dirty suffix when the working copy has
uncommitted changes under those paths. It used to shell out to `git` three
times to compute that. This repo is jj-colocated, and the hotfix procedure
documented in CLAUDE.md ("create a clean jj workspace off main, fix there,
deploy from there") produces a checkout with only `.jj` and **no `.git`** —
only the primary checkout is colocated. Every git call died with
`fatal: not a git repository`, so the one procedure written to stop unrelated
WIP reaching prod was the procedure that could not run.

This module resolves the same three facts from whichever VCS the checkout
actually has:

    head        short sha of the commit git calls HEAD (jj: `@-`, the parent of
                the working-copy commit — `@` itself is a commit git has never
                seen, so using it would produce an unresolvable tag)
    commit      per service, the last commit touching its build-input paths
    dirty       per service, whether the working copy differs under those paths

Design notes:

* **Detection is pinned to the repo root**, not walked up. git resolves
  upwards, so a checkout nested inside an unrelated git repo would silently
  answer from that repo and produce plausible-but-wrong tags. Previously this
  only failed cleanly because $HOME happens not to be a git repo — luck, not a
  guarantee.
* **Errors always raise.** The dirty flag is the cache-invalidation mechanism:
  clean yields a bare `<sha>` tag and the role's `creates:` guards then skip
  the rebuild and re-transfer. A defaulted or swallowed failure would tag a
  dirty hotfix tree as clean and silently ship the previously built image while
  reporting success. A hard failure is strictly better.
* `image_service_paths` (vars/main.yml) stays the single source of truth and
  stays in git pathspec syntax; the jj backend translates it. A second,
  jj-flavoured copy of the map would be free to drift.

CLI (how the role calls it):

    python3 deploy/_lib/source_rev.py <repo-root> '<json path map>'

emits on stdout:

    {"vcs": "jj",
     "head": "53de8e0",
     "services": {"piper": {"commit": "02aaf49", "dirty": false}, ...}}
"""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path


SHORT_SHA_LEN = 7

EXCLUDE_PREFIX = ":(exclude)"


class VcsError(RuntimeError):
    """Raised for any condition that would otherwise yield a wrong revision."""


# --- pathspec translation -------------------------------------------------


def pathspecs_to_fileset(pathspecs: list[str]) -> str:
    """Translate a git pathspec list into a jj fileset expression.

    Only the two forms actually used by `image_service_paths` are accepted:
    plain paths and `:(exclude)<path>`. Anything else magic (`:(glob)`, `:!x`,
    `:/`) is rejected rather than passed through as a literal filename, which
    would match nothing and quietly fall back to the HEAD sha.
    """
    includes: list[str] = []
    excludes: list[str] = []

    for spec in pathspecs:
        if spec.startswith(EXCLUDE_PREFIX):
            excludes.append(spec[len(EXCLUDE_PREFIX):])
        elif spec.startswith(":"):
            raise VcsError(
                f"unsupported git pathspec magic {spec!r} in image_service_paths; "
                "only plain paths and ':(exclude)<path>' can be translated to jj"
            )
        else:
            includes.append(spec)

    if not includes:
        raise VcsError(
            f"pathspec list {pathspecs!r} has no include terms, so it matches "
            "nothing and would silently resolve to the HEAD fallback"
        )

    include_expr = " | ".join(f'"{path}"' for path in includes)
    if not excludes:
        return include_expr

    exclude_expr = " | ".join(f'"{path}"' for path in excludes)
    return f"({include_expr}) ~ ({exclude_expr})"


# --- VCS detection --------------------------------------------------------


def detect_vcs(repo_root: Path) -> str:
    """Return "git" or "jj" for the checkout rooted exactly at *repo_root*.

    Colocated checkouts have both; git wins there because it is what every
    other tool in the deploy path (and the role's historical behaviour) uses.
    """
    repo_root = Path(repo_root)
    # `git worktree add` writes .git as a file pointer, not a directory.
    if (repo_root / ".git").exists():
        return "git"
    if (repo_root / ".jj").is_dir():
        return "jj"
    raise VcsError(
        f"{repo_root} is neither a git checkout nor a jj workspace "
        "(no .git or .jj at the repo root). Deploys must run from a checkout "
        "with version control, because image tags are derived from it."
    )


# --- backends -------------------------------------------------------------


def _run(repo_root: Path, argv: list[str]) -> str:
    try:
        proc = subprocess.run(
            argv, cwd=repo_root, capture_output=True, text=True, check=False
        )
    except OSError as exc:
        raise VcsError(f"could not run {argv[0]!r} in {repo_root}: {exc}") from exc
    if proc.returncode != 0:
        raise VcsError(
            f"{' '.join(argv)} failed in {repo_root} "
            f"(exit={proc.returncode}): {proc.stderr.strip() or proc.stdout.strip()}"
        )
    return proc.stdout


class GitBackend:
    name = "git"

    def __init__(self, repo_root: Path) -> None:
        self.repo_root = repo_root

    # Both commands take an explicit width. Left to itself git widens `--short`
    # and `%h` as the repo grows, to keep abbreviations unambiguous — so the
    # same checkout yields 7 chars one month and 8 the next, while the jj
    # backend stays pinned at SHORT_SHA_LEN. The image-tag shape assertion in
    # the image_delivery role requires exactly SHORT_SHA_LEN hex chars, so
    # letting git choose breaks every deploy the day it crosses the threshold.
    def head(self) -> str:
        return _run(
            self.repo_root,
            ["git", "rev-parse", f"--short={SHORT_SHA_LEN}", "HEAD"],
        ).strip()

    def last_touch(self, pathspecs: list[str]) -> str:
        return _run(
            self.repo_root,
            ["git", "log", "-1", f"--abbrev={SHORT_SHA_LEN}", "--format=%h",
             "--", *pathspecs],
        ).strip()

    def dirty(self, pathspecs: list[str]) -> bool:
        return bool(
            _run(
                self.repo_root,
                ["git", "status", "--porcelain", "--", *pathspecs],
            ).strip()
        )


class JjBackend:
    name = "jj"

    # `@-` is the parent of the working-copy commit, i.e. what a colocated
    # checkout exposes as git HEAD. `@` is the working copy itself.
    HEAD_REV = "@-"

    def __init__(self, repo_root: Path) -> None:
        self.repo_root = repo_root

    def _log(self, revset: str) -> str:
        return _run(
            self.repo_root,
            [
                "jj", "log", "--no-graph", "--ignore-working-copy",
                "-r", revset,
                "-T", f"commit_id.short({SHORT_SHA_LEN})",
            ],
        ).strip()

    def head(self) -> str:
        return self._log(self.HEAD_REV)

    def last_touch(self, pathspecs: list[str]) -> str:
        fileset = pathspecs_to_fileset(pathspecs)
        # `latest(...)` of the empty set is empty, and jj exits 0 — matching
        # `git log -1` on an unmatched pathspec, so the caller's HEAD fallback
        # behaves identically under both backends.
        return self._log(f"latest(::{self.HEAD_REV} & files({fileset}))")

    def dirty(self, pathspecs: list[str]) -> bool:
        fileset = pathspecs_to_fileset(pathspecs)
        # Uncommitted work lives in the working-copy commit `@`; its diff
        # against `@-` is the equivalent of `git status --porcelain`. jj
        # auto-tracks non-ignored files, so untracked build inputs show up
        # here just as they do in git's porcelain output.
        out = _run(
            self.repo_root,
            ["jj", "diff", "--name-only", "-r", "@", fileset],
        )
        return bool(out.strip())


def _backend(repo_root: Path, vcs: str):
    return {"git": GitBackend, "jj": JjBackend}[vcs](repo_root)


# --- top level ------------------------------------------------------------


def resolve(repo_root: Path | str, service_paths: dict[str, list[str]]) -> dict:
    """Resolve head sha plus per-service last-touch commit and dirty flag."""
    repo_root = Path(repo_root)
    vcs = detect_vcs(repo_root)
    backend = _backend(repo_root, vcs)

    services = {
        service: {
            "commit": backend.last_touch(pathspecs),
            "dirty": backend.dirty(pathspecs),
        }
        for service, pathspecs in service_paths.items()
    }
    return {"vcs": vcs, "head": backend.head(), "services": services}


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print(
            "usage: source_rev.py <repo-root> <json service path map>",
            file=sys.stderr,
        )
        return 2
    try:
        payload = resolve(Path(argv[1]), json.loads(argv[2]))
    except VcsError as exc:
        print(f"source_rev: {exc}", file=sys.stderr)
        return 1
    print(json.dumps(payload))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
