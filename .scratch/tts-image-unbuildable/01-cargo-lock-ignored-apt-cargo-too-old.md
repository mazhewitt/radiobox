# Piper TTS image can't be built from scratch: Cargo.lock is dockerignored and apt cargo is 1.75

Status: done (implemented 2026-11-11) — was: ready-for-agent — unit 2 landed 2026-11-11; remaining: unit 1 (guard test: no .dockerignore hides a committed Cargo.lock) — was: ready-for-agent (refined 2026-11-11 — the main defect is FIXED in `ec2de5e8`; two mechanical residuals remain, see "## Refined 2026-11-11" at the bottom) — was: needs-triage
Priority: medium (re-rated 2026-11-11: the cold-build failure is fixed; what remains is a guard against regressing it and the `-dirty` wakeword image landmine) — was: high
Reported: 2026-10-10
Reporter: Claude, found during the whatsmeow 405 hotfix (whatsapp-bridge-stability/06)

## Symptom

`make deploy-vm` from a fresh `~/radiobox-hotfix` jj workspace (empty
`.cache/radiobox/images/`) failed while building `radiobox-piper:v1.0.0-cbd0002`:

```
RUN cargo build --release
error: failed to parse manifest at `.../hyper-util-0.1.21/Cargo.toml`
  feature `edition2024` is required ... not stabilized in this version of Cargo (1.75.0)
```

Main and the Pi only keep working because a tar for that tag is cached
(`.cache/radiobox/images/radiobox-piper-v1.0.0-cbd0002.tar`, built 2026-09-20).
The hotfix got past this by seeding its cache from main's tars.

## Root cause (two compounding defects)

1. **`tts/.dockerignore` excludes `Cargo.lock`.** `cbd0002a` (2026-09-20, "commit
   Cargo lockfiles") committed `tts/Cargo.lock` but never removed it from the
   ignore list. So every build re-resolves to the newest crates. The committed lock pins
   `hyper-util 0.1.20`; the build pulled `0.1.21`, which needs edition 2024.
2. **The builder uses Ubuntu 22.04's apt `cargo` (1.75).** Even with the lock in
   the context, `tts/Cargo.lock` is `version = 4`, which needs cargo ≥ 1.78. So
   un-ignoring the lock alone won't fix it.

## Fix sketch

- Remove `Cargo.lock` from `tts/.dockerignore`; build with `cargo build --release --locked`.
- Replace apt `cargo` with a pinned rustup toolchain in the `ubuntu:22.04`
  builder (e.g. `rustup-init -y --default-toolchain <pinned> --profile minimal`).
  Keep the builder on 22.04: the runtime stage is `ubuntu:22.04`, and a
  `rust:*-bookworm` builder would link against a newer glibc (2.36 vs 2.35).
  Alternatively, move both stages together.
- Add a guard test, like the other deploy-lib checks, asserting that no
  `.dockerignore` excludes a committed `Cargo.lock`.
- Check the other images for the same pattern. Only `tts/.dockerignore` lists
  `Cargo.lock` today.

## Acceptance

- `podman build --platform linux/arm64 -f tts/Containerfile tts/` succeeds with
  no image cache, and the resulting binary uses the locked crate versions.

## Related hotfix-workspace landmine (same session)

`satellite/src/radiobox_wakeword.egg-info/` is tracked, and the committed
`SOURCES.txt` is stale (missing `tests/test_wakeword_verifier_hook.py`, added in
196a91f). Every `make test-local` regenerates it, which dirties `satellite/`.
The wakeword image tag then gets `-dirty-<epoch>`, and a deploy rebuilds and
ships about 630 MB and restarts wakeword for no reason. Fix: untrack `*.egg-info/`
and add it to `.gitignore`.

## Refined 2026-11-11 (Claude, no decision needed) — ready-for-agent

### Already fixed

`ec2de5e8` ("fix(tts): build Piper wrapper from the committed Cargo.lock with current Rust"):
`tts/.dockerignore` no longer lists `Cargo.lock`, the builder installs a rustup toolchain on
`ubuntu:22.04` (`tts/Containerfile:23-26`), and the build runs `cargo build --release --locked`
(line 40). That satisfies "Fix sketch" bullets 1–2 and the acceptance build.

### Remaining (two small units, any order)

**Unit 1 — guard test: no `.dockerignore` hides a committed `Cargo.lock`.**
- No such check exists (nothing under `scripts/tests/` or `deploy/_lib/tests/` mentions
  `dockerignore`). Today's `.dockerignore` files: `resolver/`, `satellite/`, `tts/`. Committed
  lockfiles: `Cargo.lock` (root) and `tts/Cargo.lock`.
- Test: for every tracked `Cargo.lock` (`git ls-files`), find the `.dockerignore` of each build context
  that contains it and assert no pattern there excludes it. Match patterns the way the builder
  does (at least: exact name, `*.lock`, and a glob covering the file; say in the test which subset
  it implements). Wire it into `make test-local` beside the other deploy-lib checks.
- Mutation-check: adding `Cargo.lock` back to `tts/.dockerignore` must red it.
- **jj note:** the test must also work in a secondary jj workspace (memory: the size-gate
  self-test assumes `git ls-files` and fails there). Either fall back to listing files without git,
  or skip with a loud message when `git ls-files` returns nothing; don't fail red for that reason.

**Unit 2 — stop tracking `satellite/src/radiobox_wakeword.egg-info/`.**
- Six files are still tracked (`PKG-INFO`, `SOURCES.txt`, `dependency_links.txt`,
  `entry_points.txt`, `requires.txt`, `top_level.txt`), although `.gitignore:44` already lists
  `*.egg-info/`. Every `make test-local` regenerates them, which dirties `satellite/`, so
  `image_delivery` tags the wakeword image `-dirty-<epoch>` and a deploy rebuilds and ships about 630 MB.
- First prove nothing needs them committed: the satellite image build installs from
  `pyproject.toml` and regenerates egg-info itself (check `satellite/.dockerignore` and the
  satellite Containerfile's install step), and the py-modules manifest guard test (memory
  `satellite-py-modules-manifest`) reads `pyproject.toml`, not `SOURCES.txt`. If something does
  read the committed files, stop and report it.
- Then `git rm --cached` the directory (jj: the equivalent untrack, so the files stay on disk), and
  in the same commit confirm `make test-local` leaves `jj status` / `git status` clean for
  `satellite/`.
- The size gate already filters `egg-info`, so its self-test counts should not move; if they do,
  move the literal in the same commit (memory `size-gate-update-baseline-selftest-literal`).

### Done when

Both units on main with `make test-local` green. After a `make test-local`, `satellite/` is clean and
`make deploy-vm` reuses the wakeword image instead of building a `-dirty` tag.

## Comments

2026-11-11 (scratch-loop, opus-implementer + adversarial-critic): unit 2 landed. Untracked `satellite/src/radiobox_wakeword.egg-info/` (six files) with `jj file untrack`; files remain on disk and `.gitignore` already covers `*.egg-info/`. Verified nothing reads the committed copies: satellite Containerfile runs `pip install .` (regenerates egg-info), the py-modules guard test reads `pyproject.toml` not `SOURCES.txt`, and the macstudio_turn_audit `--exclude=*.egg-info` is for a different package. No new test added (defect only shows as a dirty tree after a run). Mutation-test: 0 mutations inside the diff, all red. Gate: `make test-local` exit 0, size-gate self-test literal unchanged; `jj status` after gate shows only the six removals. Deferred: unit 1; confirming `make deploy-vm` reuses the wakeword image (not run).

2026-11-11 (scratch-loop, opus-implementer + adversarial-critic): unit 1 landed, issue done. Added `deploy/_lib/tests/test_dockerignore_lockfiles.py`. It reads the build list from the real `podman build` commands in `deploy/ansible/roles/image_delivery/tasks/main.yml` (`-f`, `--ignorefile`, context argument) and picks the ignore file as Podman does: `--ignorefile`, then `<context>/.containerignore`, then `<context>/.dockerignore`. A build is checked when its Containerfile runs `cargo build` and a tracked Cargo.lock sits at its context root. On the real repo that is two checks: root Cargo.lock vs `crates/radiobox-orchestrator/.dockerignore`, and `tts/Cargo.lock` vs `tts/.dockerignore`; RepoGuardTest asserts both pairs are checked. `find_lockfiles` uses git with a 30 s timeout and falls back to a tree walk (secondary jj workspaces), skipping loudly if nothing is found. Tests: MatcherTest.test_comment_line_is_not_a_pattern, CheckTest (parse_builds, clean fake repo, ignorefile hiding root lock, context dockerignore hiding lock, containerignore precedence, untracked lock ignored, tree-walk fallback), RepoGuardTest.test_no_ignore_file_hides_a_committed_cargo_lock. Mutations (9 in diff, all red): `Cargo.lock` into tts/.dockerignore; `*.lock` into the orchestrator .dockerignore; comment skip removed; `bad.append` dropped; `--ignorefile` ignored; `.containerignore` lookup dropped. Gate: `make test-local` exit 0. Critic finding rebutted: `if not lockfiles` -> `if False` is inert in a populated repo (skip branch only runs when no lockfiles are found; the fallback is tested directly by test_find_lockfiles_walks_tree_outside_git). Root `.containerignore` governs only the satellite build (no cargo build), so it is left out; bake-canned.sh and fusion/setup-host.sh use the same tts/ context. Deferred: nothing.
