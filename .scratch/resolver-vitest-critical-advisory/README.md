# Resolver: critical Dependabot advisory on vitest (<4.1.0)

Status: resolved (2026-06-07) — option 1 (bump to vitest 4)
Reported: 2026-06-03
Reporter: Dependabot (GHSA-5xrq-8626-4rwp); surfaced on `git push` to main

## Resolution (2026-06-07)

Took **option 1**: bumped `resolver/` `vitest` `^3.1.2` → `^4.1.8` (installed
4.1.8, advisory `GHSA-5xrq-8626-4rwp` fixed in 4.1.0). `npm install` reports
`found 0 vulnerabilities`.

Migrated the vitest-4 breaking change (deprecated object-as-third-argument):
14 `}, { timeout: N })` test call sites in
`tests/integration/{bbc-sounds,podcast}.integration.test.ts` rewritten to the
numeric third-arg form `}, N)`. The already-correct second-arg form
(`it(name, { timeout }, fn)` in `tests/unit/seekLiveEdge.test.ts`) and the
non-test `execSync(..., { timeout, stdio })` / `waitFor(..., N)` calls were left
untouched.

Verified: `npm test` (offline) green — 30 files / 299 tests; `vitest run
tests/integration` collects all 5 files clean (21 skipped, no deprecation
throw). The live BBC integration suite (`RADIOBOX_LIVE_INTEGRATION=1`, needs UK
access) was not run here — re-run on next UTM/UK pass to catch any deeper v3→v4
API delta beyond the timeout change.

Dependabot alert on GitHub auto-closes once the fix lands on the default branch.

## Problem

GitHub Dependabot flags **2 critical** vulnerabilities on the default branch —
both the same advisory, the two entries being the `package.json` and
`package-lock.json` manifests:

- **Advisory:** `GHSA-5xrq-8626-4rwp` — *"When the Vitest UI server is listening,
  an arbitrary file can be read and executed"* (RCE).
- **Package:** `vitest` (npm), in `resolver/` only (the satellite is Python/pytest).
- **Vulnerable range:** `< 4.1.0`. **Fixed in:** `4.1.0`.
- **Currently installed:** `vitest 3.2.4` (per the test-runner banner).

## Risk assessment (why it's flagged critical but low real-world exposure)

The exploit requires the **Vitest UI server** to be listening (`vitest --ui` /
browser mode). We only ever run `vitest run` (headless) in `npm test` / CI /
the live integration suite — the UI server is never started, and the resolver
container ships no vitest at runtime (it's a `devDependency`). So practical
exposure here is ~nil; the severity is driven by the generic advisory, not our
usage. Still: it sits on the default branch and will keep showing as 2 criticals
until resolved or dismissed.

## Fix options (triage decision)

1. **Bump `vitest` to `>=4.1.0`** in `resolver/` (the only clean fix — the
   advisory has no 3.x patched line). **Caveat: this is a major (3→4) upgrade
   with a breaking change we already hit.** The integration tests use the
   third-argument options form extensively, e.g.:
   ```ts
   it('resolves "today" ...', async () => { ... }, { timeout: 60_000 })
   ```
   Vitest 4 removes that — the runner already warns: *"Using an object as a
   third argument is deprecated. Vitest 4 will throw an error if the third
   argument is not a timeout number."* So the bump requires migrating every
   `{ timeout: N }` third-arg call site (across `tests/integration/*.ts` and
   likely unit/component tests) to either a numeric third arg or the second-arg
   options form, plus a general vitest 3→4 migration pass (config/API deltas).
2. **Dismiss / accept-risk** the Dependabot alert (dev-only, UI server unused) —
   record the rationale on the alert so it stops nagging, revisit when we next
   touch the resolver test toolchain.
3. **Do nothing now**, batch the vitest 4 migration with other resolver test
   maintenance.

Recommendation to capture at triage: option 1 is correct long-term but carries
real migration cost; if there's no near-term resolver test work, option 2
(documented accept-risk) is defensible given the dev-only/UI-unused profile.

## Scope / notes

- Confined to `resolver/` (npm). Satellite uses pytest — unaffected.
- After any bump: re-run `npm test` + the live integration suite
  (`RADIOBOX_LIVE_INTEGRATION=1`, needs UK BBC access) to catch vitest-4 API
  breakage beyond the `{ timeout }` change.
- Alert link: https://github.com/mazhewitt/radiobox/security/dependabot
