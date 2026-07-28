# Tasks

## 1. The builder (pure, no network)

- [x] 1.1 New `resolver/src/catalog/programmesIndex.ts` exporting
  `ProgrammesIndexEntry`, `parseAzPage`, `buildProgrammesIndex` and `preferredOf`.
- [x] 1.2 `ProgrammesIndexEntry` = `{ programme_id, title, kind: 'brand' | 'series',
  network_id, first_broadcast_date, title_phonetic }`. `title_phonetic` uses the
  existing `phoneticEncode` from `./directory.js` — import it, do not restate it.
- [x] 1.3 `parseAzPage(raw: string): AzPage | null` over the real envelope
  `{ atoz: { page, limit, total, offset, tleo_titles: [...] } }`. Unparseable JSON
  or a missing/!Array `tleo_titles` → `null` (a page is skipped, not fatal).
  `total` is carried so the crawler in group 2 can paginate.
- [x] 1.4 `buildProgrammesIndex(pages: AzPage[], logger): Map<string, ProgrammesIndexEntry>`
  applying, in order: keep `programme.ownership?.service?.type === 'radio'`; keep
  `programme.type` of `brand` or `series`; require a non-empty `programme.pid`
  and `programme.title`; key by PID so a repeated PID yields one entry.
- [x] 1.5 Title comes from the nested `programme.title` (already un-inverted).
  The outer `tleo_titles[].title` is the inverted A–Z display string and MUST NOT
  be read.
- [x] 1.6 `first_broadcast_date` copied verbatim when present, `''` when absent or
  null. `network_id` from `ownership.service.id`, `''` when absent.
- [x] 1.7 `preferredOf(a, b): ProgrammesIndexEntry` — the title-collision
  tie-break: `brand` beats `series`; same kind → the later
  `first_broadcast_date`; an entry with no parseable date loses to one with a
  parseable date; both dateless or equal → `a` (stable, so the caller's iteration
  order decides and the result is deterministic).
- [x] 1.8 Skipped entries counted and logged once per build, in the shape
  `parseDirectory` already uses.
- [x] 1.9 No network in this module and no fetch in its tests.

## 2. Tests (TDD — red first)

- [x] 2.1 New `resolver/tests/unit/programmesIndex.test.ts` driven by the REAL
  captured page `resolver/tests/unit/fixtures/azPlayerLetterP.json` (letter `p`,
  page 1, 30 entries, captured 2026-07-28): 7 radio/brand + 1 radio/series in,
  7 radio/episode + 3 tv/episode + 8 tv/brand + 4 tv/series out.
- [x] 2.2 The nested-title rule (1.5) pinned on REAL data. The `p` fixture CANNOT
  do this: each of the five inverted display titles it carries (`P Word, The`,
  `Pact, The`, `Pain of Emotion, The`, `Pale Horse, The`, `Panama Papers, The`)
  belongs to a bare radio episode or a television brand, so all five are filtered
  out before a title is ever read — from `p` we can only assert that no inverted
  string reaches the index, which an outer-title mutation still satisfies. The
  `c` fixture (task 2.8) supplies what `p` lacks: five inverted rows that ARE
  radio brands/series and do reach the title assignment — `p03cgmw5` `"Calendar,
  The"` → `"The Calendar"`, `m000fp5h` `"Californian Century, The"` → `"The
  Californian Century"`, `p07snlvs` `"Call of the Wild by Jack London, The"` →
  `"The Call of the Wild by Jack London"`, `b09gnnn6` `"Call to Art, A"` → `"A
  Call to Art"` (note: not always `, The`), `m000kxjp` `"Call Up, The"` → `"The
  Call Up"`. A synthetic page (2.3) additionally isolates the rule from the drift
  of a live endpoint. Verified by mutation: reading the outer
  `tleo_titles[].title` fails three real-data assertions plus the synthetic one.
- [x] 2.3 Synthetic pages for the cases the fixture cannot show: the same PID on
  two letters → one entry; a null `ownership.service` → dropped; a missing PID or
  title → skipped and counted; `first_broadcast_date` absent → `''`.
- [x] 2.4 `preferredOf` over each branch: brand-over-series both ways round,
  date comparison both ways round, dated-beats-dateless, both-dateless stable.
- [x] 2.5 `parseAzPage` on: the real fixture (`total` 643 carried through),
  malformed JSON → `null`, `{}` → `null`, `tleo_titles` not an array → `null`.
- [x] 2.6 Each test verified genuinely red before the fix — a test that passes
  with the module stubbed out is not evidence.
- [x] 2.7 Fixture provenance recorded in
  `resolver/tests/unit/fixtures/README.md` (that file currently documents only
  ARIA snapshots; add the A–Z capture with its URL, date and recapture command).
- [x] 2.8 Second REAL capture `resolver/tests/unit/fixtures/azPlayerLetterC.json`
  (letter `c`, page 1, 30 entries, `atoz.total` 874, captured 2026-07-28) driving
  its own suite: 8 radio/brand + 4 radio/series in (12 survivors); 5
  radio/episode + 6 tv/brand + 5 tv/episode + 2 rows with a literally-null
  `ownership.service.type` (`w13xttqt`, `p07t5mp9`) out (18 non-survivors). This
  capture pins BOTH the nested-title rule (2.2) and the null-ownership drop on
  real data; both were synthetic-only before. Plus a two-page test passing
  `[p, c]` to `buildProgrammesIndex` in a single call and asserting 20 entries
  (8 + 12) — the exact shape the group-3 crawler will use. Both captures and both
  synthetic pages are kept; `fixtures/README.md` records which pins what.

## 3. Crawler and refresher

- [x] 3.1 Letter crawl over 26 + `@`, `?page=N` until `offset + returned >= total`,
  politely spaced, with a per-request timeout. Note `parseAzPage` coerces a
  missing or non-numeric `total` to `0`, which that loop condition reads as
  "done after page 1" — a malformed page would silently truncate a letter rather
  than fail loudly. Distinguish `total: 0` on a NON-empty `tleo_titles` from a
  genuinely exhausted letter, and log the truncation.
- [x] 3.2 Reuse `CatalogRefresher`'s `network → snapshot → empty` ladder, 24 h
  max-age, hourly ticker, degraded fast-retry, and the "0 usable entries is a
  soft failure, don't clobber the snapshot" guard.
  **Deliberate deviation (see 5.4):** the degraded cadence is NOT
  `CatalogRefresher`'s flat 60 s. That figure is right for a one-request fetch
  racing the gluetun tunnel; here it would re-run a 523-request crawl
  back-to-back for ever under a sustained failure. This refresher uses an
  exponential backoff instead (5m → 10m → 20m → 40m → 1h ceiling, reset on
  success). `refresher.ts` keeps its 60 s and is unchanged.
- [x] 3.3 The 523-request crawl MUST NOT sit on the startup path: warm from
  snapshot, crawl in the background, log when the background crawl completes.
- [x] 3.4 Snapshot is a single-FILE bind mount, so the in-place-overwrite rule in
  `writeSnapshot` applies — no write-temp-then-rename.

## 4. Merged-path wiring (4.1-4.3 NOT this iteration; 4.4 deployment plumbing done)

- [ ] 4.1 Second lookup leg in `mergedSearch.ts`, consulted after the directory
  catalog, producing `/sounds/brand/<pid>` candidates carrying `source: "tier3"`
  so they play via `brandEpisode.ts`. That href shape applies to **both** kinds:
  `resolveBrandEpisodeVpid` works from the PID and never inspects the href, and
  series PIDs resolve through it identically (verified live 2026-07-28:
  `m000j2tz`, `m000fp5h`, `p07snlvs` in 245–398 ms). Do NOT emit
  `/sounds/series/<pid>` — `BRAND_HREF_RE` in `soundsHref.ts` would not match it
  and the candidate would go to the browser.
- [ ] 4.2 The index is NOT added to `catalogCache`; a test asserts the directory
  catalog's size is unchanged by it. These candidates must also be excluded from
  `tier1_count` and from the deterministic-clear Tier 1 short-circuit, whose
  contract is that the chosen candidate plays via RSS — assert both.
- [ ] 4.3 Title collisions resolved with `preferredOf` before a candidate is
  emitted. `preferredOf` is stable on a tie (returns `a`), so determinism
  depends on the CALLER's iteration order: build the collision groups from an
  ordered structure, not from an unordered one over pages arriving in crawl
  order, or which entry wins a tie will flap between deploys. Test it.
- [x] 4.4 Deployment plumbing for the snapshot, parallel to
  `catalog-snapshot.json`: add `RADIOBOX_PROGRAMMES_SNAPSHOT_PATH` to
  `deploy/ansible/roles/env_rendering/templates/resolver.env.j2` and the
  single-FILE bind mount to
  `deploy/ansible/roles/quadlet_install/templates/radiobox-resolver.container.j2`
  (beside the existing mount at line ~35) and
  `deploy/satellite/quadlets/radiobox-resolver.container` (line ~27). WITHOUT
  this the container writes the snapshot into its ephemeral overlay, it vanishes
  on restart, and every deploy triggers a full cold 523-request crawl —
  precisely what `warm()`-from-snapshot exists to avoid. Deferring it is safe
  only for as long as nothing instantiates `ProgrammesIndexRefresher`, so this
  task is a hard prerequisite of 4.1, not an optional follow-up.

## 5. Close-out

- [x] 5.1 `make test-local` green (exit 0); `npm run typecheck` clean;
  `openspec validate --strict sounds-programmes-index` passes. Resolver offline
  suite (`npm run test:offline`, which is what `make test-local` runs):
    - after groups 1 + 2: 521 passed
    - after group 3: **546 passed / 0 skipped, 42 files** (+25 — the
      `programmesCrawler.test.ts` suite)
  The "21 skipped" recorded here previously came from a bare `vitest run` that
  also picks up `tests/integration` (live-gated, skipped offline); the offline
  suite this project gates on reports 0 skipped.
- [x] 5.2 Groups 1 + 2 + 3 landed; groups 4–5 continue in later iterations of
  `.scratch/search-improvements/07-sounds-exclusives-catalog.md` step 3.
- [x] 5.3 Critic pass addressed. One blocking finding: calling this "a second
  Tier 1 index" collides with the shipped vocabulary, where `source: "tier1"`
  means "played by parsing RSS" — an implementer trusting that phrasing in
  group 4 would fold these into `tier1_count` and the deterministic-clear
  short-circuit, and then try to play a feedless entry via RSS. Renamed
  throughout (proposal, both deltas, module doc-comment) and both deltas now
  state the exclusion explicitly. Three "should address" findings also fixed:
  the churn caveat is carried into the spec, same-PID last-write-wins is pinned
  by a test with deliberately divergent payloads, and the `series` href question
  is settled in 4.1 against a live check.
- [x] 5.4 Critic pass on group 3 addressed. One blocking finding: the degraded
  retry cadence was copied verbatim from `refresher.ts` (`DEGRADED_RETRY_MS =
  60_000`), whose own comment justifies 60 s for a ONE-request fetch losing the
  startup race with the gluetun tunnel. Applied to a ~523-request crawl it meant
  that a sustained failure — schema drift or a block, both of which complete the
  requests and simply yield nothing usable, taking the zero-entry soft-failure
  branch that deliberately leaves `lastFetchAt` at 0 — would re-run the entire
  crawl back-to-back indefinitely against the same shared egress IP the podcast
  directory fetch and the Tier 3 browser search use, degrading unrelated
  capabilities. Replaced with an exponential backoff scoped to this refresher
  (5m → 10m → 20m → 40m → 1h ceiling, reset by a successful refresh);
  `refresher.ts` is deliberately unchanged. Measured by mutation: reverting to a
  flat 60 s produces 181 crawls in three simulated hours versus ≤8 with backoff.
  Three smaller findings also fixed: the shipped 200 ms request spacing is now
  pinned by a test that does not override `delayMs` (previously all tests passed
  0, so the politeness default was unverified), the `start()`-arms-before-the-
  crawl-resolves interaction is documented as deliberate and pinned by a test
  that runs through a full crawl plus the first tick into the hourly cadence,
  and the stale suite numbers in 5.1 are refreshed. The critic also flagged the
  missing snapshot bind mount, recorded as task 4.4.
