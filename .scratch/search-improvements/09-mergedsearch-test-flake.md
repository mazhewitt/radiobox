# Housekeeping: mergedSearch unit tests flake with 5 s timeouts under full-suite load

Status: done (implemented 2026-07-27) — the gate on
[[02-provider-routing-index-probe]], [[03-never-blind-play]] and
[[05-resolution-verdict-and-confirm]] is lifted; that test file no longer
touches the network.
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

## Comments

**2026-07-27 — re-triaged `needs-triage` → `ready-for-agent`** so the scoped
scratch-loop over this programme can pick it up first (it gates 02, 03 and 05).
Meets all four loop-ability criteria: offline-verifiable by `make test-local`,
clear test surface (the flaking file itself), no cross-service contract change.

**Decision recorded to close the one open choice in "What":** *diagnose before
you fix.* Establish whether it's cross-file pollution (shared catalog cache /
unawaited mock leaking across parallel vitest files) or genuinely slow work.
Bumping `testTimeout` is acceptable **only** if the work is legitimately heavy —
a timeout bump that papers over state leaking between test files is not a fix,
because the leak will resurface as wrong-value assertions once 02/03/05 add
cases to this file. Evidence of which cause it was belongs in the landing
comment.

**2026-07-27 — diagnosed and fixed. Cause: neither hypothesis. It was real
network I/O in a unit test.** `probeBrandRssFeeds` (`mergedSearch.ts:210-241`)
issues a real `fetch()` HEAD to `https://podcasts.files.bbci.co.uk/<pid>.rss`
for every Tier 3 `/sounds/brand/<id>` candidate not already in Tier 1 — and
only the `describe('… RSS probe at merge (task 5.2)')` block stubbed
`global.fetch`. Every other test supplying a brand-href Tier 3 candidate hit
the real BBC host, and `RSS_PROBE_TIMEOUT_MS = 5_000` is *exactly* vitest's
default `testTimeout`, so any probe that had to wait out its own abort blew the
test timeout by construction. That is why it presented as load-dependent: the
tests pass when the BBC responds fast and fail when the suite (or the network)
is busy — no state was leaking anywhere.

Evidence — deterministic repro by pointing the probe at a blackhole address:

```
cd resolver && RADIOBOX_RSS_BASE_URL=http://10.255.255.1 \
  npx vitest run tests/unit/mergedSearch.test.ts
# before: 3 failed | 20 passed — "subset title match does not short-circuit…",
#         "ranks the genuine Tier 3 'Today' match…",
#         "every merged candidate carries score…"  (the exact reported trio)
# after:  24 passed (24), tests 22ms (was 15.03s)
```

**Fix** (no `testTimeout` bump — the work was never heavy, it was I/O):

- `tests/unit/mergedSearch.test.ts` — file-level `beforeEach` stubs
  `global.fetch` to a 404 `Response` ("no RSS feed", the neutral outcome) for
  every test in the file, so tests added later by [[02-provider-routing-index-probe]]
  and [[03-never-blind-play]] are network-safe without their authors having to
  remember. The 5.2 block's per-test `mockResolvedValueOnce` overrides stack on
  top and behave unchanged.
- New regression-guard test asserting the brand probe goes through the stub with
  the expected RSS URL and `HEAD` — a future reintroduction of real network I/O
  fails on an assertion instead of returning as a flake.
- `src/mergedSearch.ts` — `RSS_PROBE_TIMEOUT_MS` now honours
  `RADIOBOX_RSS_PROBE_TIMEOUT_MS`; unset (production, and every deploy target —
  the var is declared nowhere) keeps the identical 5 s default.

Verification: blackhole repro green ×2 (24/24), `make test-local` green ×2
(exit 0, 37 test files). Critic pass found no blocking issue; its two actionable
points — record the diagnosis here, and don't let `|| 5_000` swallow an explicit
`0` — are both folded in above and into the code.
