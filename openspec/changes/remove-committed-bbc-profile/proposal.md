## Why

A live Chromium profile is tracked in git: `resolver/.bbc-profile/` — 630 files
(~52 MB) including `Default/Cookies`, `Default/Login Data` and
`Default/Web Data`, written by the one-off `resolver/scripts/capture-bbc-radio1.mjs`
probe. Anyone with repo access (or any leaked clone) holds BBC ID session
material. The `resolver-packaging` spec already requires that no secrets live in
the container image, but nothing extends that guarantee to the repository
itself — and the existing `.gitignore` proves the intent (it excludes
`bbc-storage-state.json` and `*.ovpn`) while missing this directory. Found by
the 2026-08-30 architecture-debt survey
(`.scratch/architecture-debt-survey/01-committed-bbc-profile-and-stale-artifacts.md`).

## What Changes

- Untrack and ignore `resolver/.bbc-profile/` (and any future browser-profile
  directories under `resolver/`).
- Treat the exposed BBC ID session as compromised: invalidate it (sign out /
  re-authenticate so new session state is captured fresh outside git) and
  decide whether the BBC ID password rotates.
- Decide and execute the history question: purge the blobs from git history
  (jj/git filter-repo — coordinate with the colocated `.jj` repo) or accept the
  historical exposure and only fix the tip. Recorded as a design decision.
- Repo-hygiene cleanup riding along: untrack the five stale
  `resolver/test_output*.log` files, move `@playwright/test` from dependencies
  to devDependencies (imported nowhere), and fix or delete the stale
  `capture-bbc-radio1.mjs` probe script that wrote the profile.
- Add a guard so this class of leak fails fast next time: a `make test-local`
  check that no tracked file under `resolver/` matches known
  browser-profile/session patterns (`Cookies`, `Login Data`, `*.pma`, etc.).

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `resolver-packaging`: extend the existing secrets requirement ("Secrets SHALL
  NOT be baked into the image") with a repository-level requirement — BBC
  session material (storage state, browser profiles, cookies) SHALL NOT be
  tracked in version control, enforced by an automated check.

## Impact

- Deployment targets: none at runtime — the tracked profile is dead weight; the
  live session state is the host-mounted `bbc-storage-state.json` per
  `resolver-packaging`. No tier behaviour changes (T1/T2/T3 untouched).
- Repo: `.gitignore`, `resolver/package.json`, `resolver/scripts/`, a new guard
  script wired into `make test-local`; possibly a history rewrite touching all
  clones (dev laptop, any CI checkouts) — the jj colocated repo makes a rewrite
  a coordinated, human-supervised step.
- Phase: maintenance/hardening of the Phase-2+ resolver stack; no roadmap
  feature work.
