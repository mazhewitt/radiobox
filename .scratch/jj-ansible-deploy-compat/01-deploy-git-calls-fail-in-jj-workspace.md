# Deploys can't run from a jj workspace — image_delivery shells out to git

Status: ready-for-human (implemented 2026-09-20; verification owed: a fresh `jj workspace add --revision main` checkout runs the `image_delivery` build tasks with no manual copying — then close and fix the CLAUDE.md hotfix recipe + memory `hotfix-workspace-deploy-prereqs`)
Reported: 2026-07-27
Resolved: 2026-07-27 (implementation; see "Resolution" below)
Reporter: agent (noticed while working in a `jj workspace add` checkout)

## Resolution (Option 1 — VCS-aware)

Implemented in a clean jj workspace (`~/radiobox-jj-deploy`), which reproduced
the bug on creation (`fatal: not a git repository`).

The three git shell-outs are replaced by one call to a new helper,
`deploy/_lib/source_rev.py`, which detects the VCS **at the repo root** and
answers from whichever is present:

| fact | git | jj |
|---|---|---|
| head | `git rev-parse --short HEAD` | `jj log -r @- -T 'commit_id.short(7)'` |
| last touch | `git log -1 --format=%h -- <paths>` | `jj log -r 'latest(::@- & files(<fileset>))'` |
| dirty | `git status --porcelain -- <paths>` | `jj diff --name-only -r @ <fileset>` |

`image_service_paths` stays the single source of truth in git pathspec syntax;
the helper translates `:(exclude)X` into a jj fileset difference. A second
jj-flavoured copy of the map would have been free to drift.

Answers to the two "to verify" items in the original report:

- **The revset for "last commit touching these paths" is proven against the
  real pathspec map.** All 8 services resolve to byte-identical shas under both
  backends on this repo's actual history — including the `:(exclude)` case
  (resolver → `51f950c`, chromium → `eee8353`). `latest()` of the empty set
  yields empty output and exit 0, matching `git log -1` on an unmatched
  pathspec, so the HEAD-fallback branch behaves identically under both.
- **Option 3 (colocating secondary workspaces) was not needed** and remains a
  dead end as suspected.

Both hazards the report flagged are addressed explicitly, not incidentally:

- **No lenient failure.** Every backend error raises; there is no
  `ignore_errors` / `failed_when: false` anywhere on this path, and a unit test
  asserts that a broken repo raises rather than reporting clean. A comment in
  the role records why, for the next person tempted to paper over a failure.
- **Detection is pinned to the repo root, not walked up.** git resolves
  upwards, so a workspace nested inside an unrelated git repo would previously
  have answered from *that* repo and produced plausible-but-wrong tags — it
  failed cleanly only because `$HOME` happens not to be a git repo. That is now
  a hard error instead of environmental luck.

Unsupported pathspec magic (`:(glob)`, `:!x`, `:/`) is rejected at deploy time
rather than passed through, since jj would silently match nothing and the
service would fall back to the HEAD sha.

### Verification done

- `deploy/_lib/tests/test_source_rev.py` — 25 tests, green. Covers pathspec
  translation, VCS detection, both backends, and a jj-vs-git equivalence suite
  that builds a real git repo, colocates it, runs `jj workspace add`, asserts
  the workspace has **no `.git`**, then requires identical output from both
  backends. Picked up by `make test-local` through the existing
  `python3 -m unittest discover -s deploy/_lib/tests` step.
- The role's rev-resolution tasks were run verbatim under real
  `ansible-playbook` from the `.git`-less workspace: all 8 tags resolved and the
  `whatsapp_image_tag` regression gate passed.
- `make test-local` (via `./deploy/test-all.sh local`): green, exit 0.

### Still outstanding

- The `make test-all` VM leg has **not** been run, nor a real `make deploy-vm`
  from the workspace — that would exercise the downstream build/export/transfer
  path end to end. That is the remaining confirmation.

### Also changed

- `.claude/skills/jj-workspaces/SKILL.md` — corrected the claim that all
  git-based tooling keeps working; only the *primary* checkout is colocated.
  Adds the rule that new `git` shell-outs under `deploy/` must go through the
  helper.
- `deploy/ansible/roles/image_delivery/vars/main.yml` — documents that the
  pathspec syntax is now constrained by the translator.

## The collision

`CLAUDE.md` documents the safe hotfix procedure as:

> Prod deploys ship the working tree they run from. Never run `make update-pi` /
> `deploy-pi` / `deploy-macstudio` from a checkout carrying unrelated WIP — for
> hotfixes, create a clean jj workspace off main
> (`jj workspace add --revision main ~/radiobox-hotfix`), make only the fix
> there, and deploy from that workspace.

**That procedure cannot work.** `jj workspace add` creates a workspace with only
`.jj` — there is **no `.git`** (only the primary checkout is colocated). The
`image_delivery` role shells out to `git` three times to compute image tags:

| `deploy/ansible/roles/image_delivery/tasks/main.yml` | Command | Purpose |
|---|---|---|
| :66 | `git rev-parse --short HEAD` | HEAD fallback for new service paths |
| :85 | `git log -1 --format=%h -- <paths>` | per-service last-touch commit |
| :98 | `git status --porcelain -- <paths>` | per-service dirty flag |

All three are `delegate_to: localhost` with `chdir: {{ playbook_dir }}/../..`,
i.e. they run against the repo root of whatever checkout you invoked from.

Verified in `~/radiobox-qwen-handoff` (a `jj workspace add` checkout):

```
[git rev-parse --short HEAD]              exit=128  fatal: not a git repository
[git log -1 --format=%h -- resolver/]     exit=128  fatal: not a git repository
[git status --porcelain -- resolver/]     exit=128  fatal: not a git repository
```

No deploy target guards against this — `deploy-pi`, `update-pi`, `deploy-vm` and
`deploy-macstudio` all go straight to `ansible-playbook` / `deploy.sh`.

## Why it matters beyond a confusing error

Today this fails **loudly and early**: the play dies on the first git task before
anything is built or shipped, so it is currently an annoyance, not a hazard. Two
things make it worth fixing properly rather than papering over:

1. **The documented hotfix path is the one that breaks.** The procedure exists
   precisely so an urgent prod fix doesn't ship unrelated WIP. Right now,
   following it produces `fatal: not a git repository` at the worst possible
   moment, and the tempting recovery — deploy from the dirty main checkout — is
   the exact thing the rule forbids.

2. **Do NOT "fix" this with `ignore_errors` / `failed_when: false`.** The
   `git status --porcelain` call is the cache-invalidation safety mechanism: empty
   output means clean, which yields a bare `<sha>` tag, and the per-service
   `creates:` guards then skip the rebuild and re-transfer. If that call were made
   lenient, a dirty hotfix tree would be tagged as clean and the deploy would
   **silently ship the previously-built image** while reporting success. A hard
   failure is much better than that.

   Related latent hazard: git walks *up* from `chdir`. It failed cleanly here only
   because `$HOME` happens not to be a git repo. A workspace created inside any
   git-tracked directory would resolve to the wrong repo and compute plausible but
   wrong tags. That's environmental luck, not a guarantee.

## Options (need a decision)

1. **Make the three tasks VCS-aware.** Detect `.jj` present + `.git` absent and
   use jj equivalents: `jj log -r @- -T 'commit_id.short()'` for HEAD,
   `jj diff --name-only -- <paths>` (or `jj status`) for dirty. Keeps the
   documented hotfix workflow intact. **To verify:** the revset for "last commit
   touching these paths" — something like
   `jj log -r 'latest(::@ & files("<path>"))'` — needs proving against the real
   pathspec map in `vars/main.yml`, including the `:(exclude)...` entries, which
   are git pathspec syntax with no direct jj equivalent.
2. **Refuse to deploy outside a colocated checkout.** A preflight assert on
   `.git` presence with a message naming the fix. Cheapest and safest, but it
   retires the documented hotfix path, so `CLAUDE.md` needs a replacement recipe —
   probably "`jj new main` in the primary colocated checkout, fix, deploy there",
   which gets a clean tree without a second workspace.
3. **Colocate secondary workspaces.** Would fix it transparently if supported.
   **To verify — likely a dead end:** `jj git init --colocate` applies to the
   primary repo; there appears to be no supported way to give a
   `jj workspace add` checkout its own `.git`.
4. **Stop deriving tags from VCS inside the role.** Have the caller pass rev and
   dirty flags in as extra-vars, computed by whatever wrapper invokes the
   playbook. Most decoupled, but moves logic into the Makefile/scripts and risks
   the two paths drifting.

Option 1 preserves the workflow the rule was written to protect; option 2 is the
one-line change that makes the failure honest. They are not exclusive — 2 is a
reasonable stopgap to land immediately even if 1 is the eventual answer.

## Evidence trail

- `deploy/ansible/roles/image_delivery/tasks/main.yml:64-107` — the three git
  tasks and their `delegate_to`/`chdir`.
- `deploy/ansible/roles/image_delivery/vars/main.yml` — `image_service_paths`,
  including git-specific `:(exclude)` pathspecs.
- `Makefile:33,44,47,146` — deploy targets, none with a VCS guard.
- Commands above re-run in `~/radiobox-qwen-handoff` on 2026-07-27.

## Related

- `CLAUDE.md` (Development environment) — the hotfix procedure this contradicts.
- `.claude/skills/jj-workspaces/` — the skill that tells you to use workspaces for
  parallel sessions; worth a warning there that deploys must not be run from one.

- 2026-09-13 (Claude): the git shell-out fix holds (`source_rev.py` resolved `09cf798` from a fresh workspace), but a fresh `jj workspace add` checkout still cannot deploy as-is for two other reasons: no `resolver/node_modules` (`sh: tsc: command not found` in the resolver image build) and no root `Cargo.lock` (untracked, so the orchestrator Containerfile's `COPY Cargo.toml Cargo.lock ./` fails). Both fail on the laptop before anything reaches the target. Workaround used for the bbc-episode-topic-and-list prod deploy: `npm ci` in the workspace and copy `Cargo.lock` + `tts/Cargo.lock` from the primary checkout. Proper fix: commit the Cargo lockfiles and have `update.yml` run `npm ci` (or build the resolver inside its Containerfile).

- 2026-09-20 (Maz, via Claude): **decision — both.** Commit the Cargo lockfiles
  (application crates; standard call) and drop the redundant host-side
  `npm run build` from the resolver image task (the Containerfile's builder
  stage does `npm ci` + `npm run build` itself). Check `deploy/test-all.sh:107`
  separately — it also runs `npm run build` on the host, but that is for the
  local test leg, not the image, and needs `node_modules` anyway for vitest.
- 2026-09-20 (Claude): **implemented.** `Cargo.lock` + `tts/Cargo.lock` tracked
  (`.gitignore` rule removed with a comment); the host-side `npm run build &&`
  dropped from "Build resolver image (arm64)" in `image_delivery/tasks/main.yml`
  (the Containerfile builder stage does it). `ansible-playbook --syntax-check`
  green. Side effect worth knowing: `image_service_paths.orchestrator` already
  listed `Cargo.lock`, so the orchestrator image tag now really changes on a
  dependency bump. Verification from a fresh workspace owed (below).
