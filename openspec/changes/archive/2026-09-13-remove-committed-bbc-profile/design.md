## Context

`resolver/.bbc-profile/` (630 tracked files, ~52 MB) was committed once, in
`6005a453` ("major milestone - e2e working", 2026-05-03), and never modified
since. It contains a full Chromium profile including `Default/Cookies`,
`Default/Login Data`, `Default/Login Data For Account` and `Default/Web Data`.
It was written by `resolver/scripts/capture-bbc-radio1.mjs`, a one-off local
BBC-auth probe that launches Chromium with `userDataDir: resolver/.bbc-profile`.

Exposure assessment (verified 2026-08-30):
- The GitHub remote (`mazhewitt/radiobox`) is **private**; this is a solo
  project. Exposure = anyone with repo access plus every clone (laptop, VM
  checkouts, any cloud sessions).
- The runtime session path is unaffected: production auth state is the
  host-mounted `bbc-storage-state.json` (per `resolver-packaging`), which was
  **never** tracked in git. The tracked profile is dead weight — nothing in
  `src/`, the Makefile, or Ansible reads `.bbc-profile`.
- Version control is jj (colocated). History rewrites must go through a
  coordinated step, not a casual `git filter-repo` in the dev checkout.

## Goals / Non-Goals

**Goals:**
- No browser-profile or session material tracked at the tip of the repo.
- The exposed BBC session rendered worthless (invalidated), regardless of what
  happens to history.
- An automated guard so a future profile/session file fails `make test-local`.
- Ride-along hygiene: stale `test_output*.log` files untracked,
  `@playwright/test` out of production dependencies, the probe script made safe
  or deleted.

**Non-Goals:**
- No change to how the resolver authenticates or stores session state at
  runtime (`bbc-storage-state.json` mount untouched).
- No general secret-scanning infrastructure (gitleaks etc.) — the guard is a
  targeted tracked-file pattern check only.
- No T1/T2/T3 behaviour change.

## Decisions

1. **Invalidate the session rather than trust cookie expiry.** Sign out /
   force re-auth of the BBC ID so the leaked cookies are dead server-side, and
   rotate the BBC ID password (it lives in `resolver.env` on hosts, not in
   git — rotation is cheap and closes the "cookies imply account access"
   worry). Alternative — assume 4-month-old cookies are expired — rejected:
   unverifiable from our side.

2. **Purge history, as a separate human-supervised step.** Because the repo is
   private and solo, tip-removal alone would be defensible; but the repo is
   also cloned into VMs/cloud sessions and 52 MB of blobs is real weight, so
   the default is `git filter-repo --invert-paths --path resolver/.bbc-profile`
   (plus `resolver/test_output*.log`) followed by a force-push and
   re-clone/re-sync of every checkout. jj colocated caveat: after the rewrite,
   re-import the jj repo (`jj git import`; if that misbehaves, re-clone and
   re-add workspaces). This step is **human-run** — it rewrites every commit
   since May and must not run from an agent loop. The tip-level fix (task
   group 1) lands first and is safe even if the purge is deferred.

3. **Guard = tracked-pattern check wired into `make test-local`.** A small
   script (`scripts/check_no_session_artifacts.sh`) failing if `git ls-files`
   matches profile/session patterns: `.bbc-profile/`, `Cookies`,
   `Login Data*`, `*.pma`, `test_output*.log`, `bbc-storage-state*.json`.
   Same shape as the existing 800-line size tripwire: cheap, offline,
   list-driven. Alternative — adopt gitleaks — rejected as a heavier dependency
   than one grep needs (content-scanning SQLite cookie jars is noisy).

4. **Fix the probe script by redirecting, not deleting blind.**
   `capture-bbc-radio1.mjs` still references an old machine's home path; point
   its `userDataDir` at an ignored scratch location — or delete it during
   implementation if confirmed dead (nothing imports it).

## Risks / Trade-offs

- [History rewrite breaks clones/jj workspaces] → sequence it: tip fix merges
  first; purge is a scripted checklist run by the human with other sessions
  stopped; keep a pre-rewrite backup bundle until verified; re-clone is the
  recovery path for any wedged workspace.
- [Guard false-positives on legitimate future files] → patterns are anchored
  and list-driven; editing the list is a one-line reviewed change, like the
  size-tripwire baseline.
- [BBC re-auth friction (cf. the make-spotify-auth replay landmine on the
  Spotify side)] → re-auth on the VM first, prod second; verify resolver
  `/health` reports `session.authenticated` after.

## Migration Plan

1. Land the tip fix (untrack + ignore + guard + dep/script cleanup) — normal
   merge, `make test-local` green.
2. Invalidate the BBC session + rotate the password; re-auth; verify `/health`.
3. Human runs the history-purge checklist (filter-repo, force-push, re-sync
   clones and jj workspaces). Rollback: steps 1–2 need none; for 3, restore
   from the backup bundle if verification fails.

## Open Questions

- Only *when* to run step 3. If the human instead explicitly accepts the
  historical exposure (private repo), record that decision here and the change
  is complete after steps 1–2.
