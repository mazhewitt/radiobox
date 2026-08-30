# Committed BBC browser profile (cookies + login data) and stale artifacts in resolver/

Status: promoted → openspec/changes/remove-committed-bbc-profile (2026-08-30); delete this file when the change lands
Reported: 2026-08-30
Reporter: architecture-debt survey (Claude, improve-codebase-architecture skill)
Severity: critical (security/hygiene, not architecture)

## Problem

A live Chromium profile is tracked in git: `resolver/.bbc-profile/` — **630 files,
~52 MB**, including `Default/Cookies`, `Default/Login Data`,
`Default/Login Data For Account`, `Default/Web Data`, cache blobs and shader
caches. Verified via `git ls-files resolver/.bbc-profile`.

It was written by `resolver/scripts/capture-bbc-radio1.mjs:19-22` (a one-off
local BBC-auth probe; its header still references an old
`/Users/mazdahewitt/projects/…` path). `.gitignore` carefully excludes
`bbc-storage-state.json` and `*.ovpn` but not this directory.

Also committed alongside:
- Five stale build logs: `resolver/test_output.log`, `test_output_bbc.log`,
  `test_output_v3.log`, `test_output_v5.log`, `test_output_v6.log` (v3 == v5,
  `.log` == v6).
- `@playwright/test` is a **production** dependency (`resolver/package.json`)
  and is imported nowhere in `src/` or `tests/`.

## Why ready-for-human

Any BBC ID session material in that profile should be treated as potentially
compromised (the repo history is the exposure surface). Deciding whether to
purge history (filter-repo/BFG) vs just delete-and-ignore, and whether to
rotate the BBC account credentials, is a human call.

## Direction

1. Add `resolver/.bbc-profile/` and `resolver/test_output*.log` to `.gitignore`,
   `git rm -r --cached` them.
2. Decide on history purge + BBC session/credential rotation.
3. Move `@playwright/test` to devDependencies or drop it.
