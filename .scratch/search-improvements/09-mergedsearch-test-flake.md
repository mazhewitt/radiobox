# Housekeeping: mergedSearch unit tests flake with 5 s timeouts under full-suite load

Status: needs-triage — **fix this first if you're picking up
[[02-provider-routing-index-probe]], [[03-never-blind-play]] or
[[05-resolution-verdict-and-confirm]]**: it flakes exactly the test file those
slices edit, so you'd be debugging your own change against a noisy baseline.
Reported: 2026-07-26
Reporter: agent (found while landing the voice-help change — unrelated to it)

## What

`resolver/tests/unit/mergedSearch.test.ts` intermittently fails `make test-local`
with `Test timed out in 5000ms` — different subsets each run ("subset title match
does not short-circuit", "ranks the genuine Tier 3 'Today' match…", "every merged
candidate carries score…"). In isolation
(`npx vitest run tests/unit/mergedSearch.test.ts`) it passes 23/23 repeatedly
(3/3 clean runs, plus one full-file pass immediately after a full-suite failure).
Tree was clean at `6ed2380` (unified candidate scorer) — these are the tests
touched by that change.

Smells like either vitest worker contention pushing a slow path over the 5 s
default, or cross-file test pollution (shared catalog cache / unawaited mock?).
Worth a look at whether `setCatalogCache` + `vi.mocked(searchCandidates)` leak
across parallel files, or just bump `testTimeout` for this file if the work is
legitimately heavy.

Repro: `make test-local` (fails ~1 in 2 on this laptop); isolation runs pass.

## Why it's in this programme

It isn't a search *improvement* — it's search *hygiene*. It lives here because
`mergedSearch.test.ts` is the test surface for three of the slices above, and a
1-in-2 flake there will make that work miserable to verify.

## Related

- [[03-never-blind-play]] — adds the `phonetic` flag assertions to this file
- [[02-provider-routing-index-probe]] — adds catalog-match coverage nearby
