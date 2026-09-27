# Resolver: duplication clusters — span ceremony, twin refreshers, twin search legs, 4x error mapping, 4x live-shim URL

Status: ready-for-agent (2026-09-27 — next: R7 span emission + the §7 debug-route scout, see the second-round Comment; six seams landed via workflow, one commit each: R1 urls.ts ce5b2ba60042, R2 errorMessage/fetchWithTimeout/ensureVpnReady 14f7d9e3a560, R3 route error mapping d9e1e67fa341, R4 SnapshotRefresher d264e9dc460b, R5 searchCorpus 40f625c895ee, R6 README/watchdog headers/auth.ts port + tests e2fdb6ed581a; none escalated; `make test-local` green (EXIT=0, no reds); **`make test-all` EXIT=0 2026-09-27 (deploy-vm + full VM e2e)** before the item is done; R7 span ceremony still queued as a follow-on run) — was: ready-for-agent (greenlit 2026-09-27, Maz — mechanical clusters §2, §3, §4, §5, §7-auth-tests + README run as a workflow after 09, one seam per commit; **§1 span ceremony also GO** as a follow-on seam R7 with a span-set characterisation test first; §6 tier taxonomy DEFERRED (not wontfix); §7 debug-route gating = scout first) — was: ready-for-human (triaged 2026-09-13)
Reported: 2026-08-30
Reporter: architecture-debt survey (Claude, improve-codebase-architecture skill)
Severity: high in aggregate (each cluster is a missing deep module)

## 1. Span ceremony as control flow

12 empty `withSpan(..., async () => {})` calls (`src/resolver/cascade.ts:44,
76, 131-136, 140, 189`; `src/resolver/index.ts:66, 74`): every code path must
hand-emit no-op spans for tiers it didn't run to satisfy "exactly one span per
tier per cascade entry". The rule is enforced by copy-paste at ~10 sites, with
long comments (cascade.ts:110-118, 145-155) explaining why the spans can't
move. Any new branch that forgets 2-3 dummy spans silently breaks the log
contract the span-archive/DuckDB surface depends on.
**Direction:** cascade returns a per-tier outcome record; emit all three spans
once, from data. (`searchAudio.ts`'s whole 40-line existence is this problem.)

## 2. Twin refresher classes

`catalog/refresher.ts:29-98` (CatalogRefresher) vs
`catalog/programmesCrawler.ts:387-539` (ProgrammesIndexRefresher): same fields,
same methods, same self-rearming ticker, same REFRESH_INTERVAL_MS /
REFRESH_MAX_AGE_MS constants declared twice; only the load fn and backoff
policy differ. `defaultSnapshotPath()` / `isNonEmptyString()` also duplicated.
**Direction:** one generic `SnapshotRefresher<T>` parameterised by load +
backoff; the two become configs.

## 3. Twin corpus-search legs inside mergedSearch.ts

`tier1Search` (175-227) vs `programmesIndexSearch` (314-359), `toCandidate`
(73-82) vs `toIndexCandidate` (269-313): identical best-token-score +
phonetic + dedupe algorithm, differing only in corpus/comparator/mapper — the
doc comment at 322-333 is an essay explaining the diff.
**Direction:** one `searchCorpus(entries, name, {compare, toCandidate, …})`.

## 4. Error mapping written four ways + duplicated routes

`index.ts:41-50`, `resolveRoute.ts:16-36`, `playRoute.ts:255-269`, plus 8
ad-hoc `catch → 500 {kind:'internal'}` blocks; `/search` alone skips browser
recovery. `/resolve/chosen` and `/play/chosen` are byte-identical 35-line route
bodies including comments; `ensureVpnReady` duplicated verbatim
(cascade.ts:13-18, playRoute.ts:15-20); fetch+AbortController timeout
boilerplate re-implemented in 7 modules; `errorMessage()` defined twice,
inlined 22 more times.
**Direction:** one Fastify `setErrorHandler` keyed on `ResolverError.kind`;
one `fetchJson(url, {timeoutMs, retries, turnId})` (also centralises the
hand-added `X-Radiobox-Turn` header).

## 5. Live-shim URL defined four times, one copy justified by an import cycle

Built in `liveShimReopen.ts:106-110`, regex-matched in `liveShim.ts:190`,
routed in `index.ts:273`, and `liveShim.ts:216-219` hard-codes a mirror of
`LIVE_HLS_BASE_URL` with a comment admitting it avoids an import loop — while
the exported builder `tier2MediaSelector.ts:138` `liveShimUrl()` is dead.
**Direction:** tiny import-free `urls.ts` holding both bases + builders.

## 6. Tier taxonomy no longer matches the code

`tier2MediaSelector.ts:315` returns `tier: 'tier3'` from the tier-2 module;
`mergedSearch.ts` mints `source: 'tier3'` from an in-memory index that never
touches a browser; a 20-line comment (169-174) justifies tagging a
not-in-catalog PID as tier3. "T1 RSS / T2 API / T3 browser" is true of the
directory layout, not the wire values.
**Direction:** separate `resolution_method` from `candidate_source` on the
wire; keep `tier` only if the orchestrator contract needs it.

## 7. Convention violations + untested I/O core

CSS selectors despite the ARIA-roles convention: `index.ts:80-93` (/snapshot
takes raw CSS from the wire), `:144-153`, `:216-221` (/evaluate runs arbitrary
caller JS), `vpidExtraction.ts:183-233`, `auth.ts:60-83` — while
`bbcChallenge.ts:20-24` documents the convention being violated. And no unit
tests at all for `auth.ts`, `vpn.ts` (the gate on every play path),
`browser.ts` recovery, `cascade.ts` (only indirect), `schedules.ts`.
**Direction:** one `SoundsPage` port with role-based methods; gate
/snapshot + /evaluate behind a debug flag; give vpn/auth injectable fetch/Page.

## Also

README.md:15-40 documents `/playback/*` routes that don't exist (real routes:
`/play`, `/pause`, `/stop`, `/state` in playRoute.ts) with a "MUST"; README:10
claims "no in-process relaunch" while browser.ts:158-186 implements it.

## Comments

- 2026-09-27 (Claude, re-verification against HEAD 5ccc7d8f): **still valid in aggregate; two sub-claims fixed, one cluster grew, several test claims were wrong when written.**
  - **§1 span ceremony: 12 → 17** empty `withSpan` no-ops (cascade.ts 15: 46, 94, 122-124, 152-154, 190-191, 199-200, 212, 262, 267; resolver/index.ts 2: 71, 79). The relevance-floor refusal (00834139), the VPN/browser gate skips (08f75b61) and the browser-down tier2 skip (33f0054c) each had to add dummy spans — the failure mode the note predicted. `searchAudio.ts` is 63 lines and now also exports `relevanceScore`.
  - **§2 twin refreshers: hold and drifted further.** No shared base; the programmes retry policy diverged (exponential + `running`/`failures`), with a comment at `programmesCrawler.ts:66-84` explaining why it does not reuse the other's constant. `isNonEmptyString` is now defined **3×**; `defaultSnapshotPath` 2× with different env vars. No catalog/ commits since 2026-07-28.
  - **§3 twin search legs: hold.** `tier1Search` (185-231) vs `programmesIndexSearch` (324-368), `toCandidate` (83) vs `toIndexCandidate` (279). The Spotify sound-alike commit (5c25b8e2) added a **third, cross-language phonetic matcher** in Rust (`spotify/search_phonetic.rs`, `rphonetic`, MIN_PHONETIC_CODE_LEN 2 vs the resolver's 4) — no shared helper.
  - **§4 error mapping: mostly holds.** 4 hand-written mappings (index.ts:42-51, resolveRoute.ts:16-37, playRoute.ts:291-303, playRoute.ts:266-269); **9** ad-hoc `500 {kind:'internal'}` blocks; `/search` still skips browser recovery; `ensureVpnReady` still duplicated (cascade.ts:13-18, playRoute.ts:16-21); AbortController boilerplate in exactly 7 modules; `errorMessage` defined 2× + `formatError`, inlined 21×; no `setErrorHandler`. **Partly fixed:** `/resolve/chosen` + `/play/chosen` share `chosenCandidate.ts` since 6052d41d (09-11); the route bodies now differ only in the post-resolve step and catch. **New:** `/play` and `/play/chosen` get *no* browser recovery at all (`mapPlaybackError` never calls `maybeScheduleBrowserRecovery`), unlike `/resolve/*`; the two recovery helpers disagree on status (503 `browser_unavailable` vs 502 `{error}`); six fetch sites have no timeout at all (schedules.ts:74, liveShim.ts:108/142/148, tier2MediaSelector.ts:247, tier1Rss.ts:66); `BBC_SOUNDS_SEARCH` declared 2×; `/search` copies the results-region locator from vpidExtraction.ts verbatim.
  - **§5 live-shim URL: 4 → 3.** Dead `liveShimUrl()` deleted 7e5e182e (08-31); the `LIVE_HLS_BASE_URL` mirror + import-loop comment removed and the route extracted to `liveShimRoute.ts` in 5c8fa454 (09-21). Remaining: builder `liveShimReopen.ts:107/115` (re-parses `PORT` itself, duplicating index.ts:28), regex `liveShim.ts:195`, route `liveShimRoute.ts:19`. No `urls.ts`.
  - **§6 tier taxonomy: holds** (`tier2MediaSelector.ts:297` returns `'tier3'` for on-demand; `mergedSearch.ts:193/291` mints `source:'tier3'` from memory; justification comment now at 172-183 plus five scattered echoes).
  - **§7 CSS selectors: hold** (index.ts:77-97 `/snapshot`, 147-156 `/search`, 226-240 `/evaluate`; vpidExtraction.ts:183-231; auth.ts:60-83). **Test claims were mostly wrong on Aug 30:** browser.ts recovery (`browser.test.ts:102`, April), cascade (`resolverModule.test.ts`, May) and schedules (`schedules.test.ts`, May) were already tested; `vpn.ts` gained three test files 09-20/24. Only **auth.ts** is genuinely untested (only ever `vi.mock`'d).
  - **README: holds** — `README.md:10` "no in-process relaunch" vs `browser.ts:164-190` `scheduleBrowserRecovery`; `README.md:14-38` documents `/playback/*` with a MUST; real routes are `/play`, `/pause`, `/unpause`, `/stop`, `/state`. Last edited 2026-07-07.

- 2026-09-27 (Maz, via Claude): **decision — GO for the mechanical clusters, run as a sequential workflow after 09.** Seams: (R1) import-free `urls.ts` holding the live-shim and live-HLS bases + builders, used by `liveShimReopen.ts`, `liveShim.ts`'s regex and `liveShimRoute.ts`; `PORT` parsed once; `BBC_SOUNDS_SEARCH` defined once. (R2) one `errorMessage()` replacing the 2 definitions + 21 inline copies (and `formatError` where identical); one `fetchWithTimeout(url, {timeoutMs, headers, turnId})` replacing the 7 AbortController copies **with each site's existing timeout value preserved** and the `X-Radiobox-Turn` header centralised; `ensureVpnReady` defined once. The six fetch sites with no timeout stay as they are (adding one is a behaviour change) and are listed in this file. (R3) one Fastify `setErrorHandler` keyed on `ResolverError.kind` replacing the 9 ad-hoc `500 {kind:'internal'}` blocks and unifying the 4 hand-written mappings — **every route's status + body must be byte-identical**: `npm run test:contract` must leave `contracts/` unchanged, and the route tests are the oracle. `/search`'s missing recovery and `/play`'s missing recovery stay as they are (behaviour changes) and are recorded here. (R4) one generic `SnapshotRefresher<T>` parameterised by load fn + backoff policy; `CatalogRefresher` and `ProgrammesIndexRefresher` become configurations that keep their differing retry policies; `isNonEmptyString` and `defaultSnapshotPath(envVar, fileName)` defined once. (R5) one `searchCorpus(entries, name, {compare, toCandidate, ...})` behind `tier1Search` and `programmesIndexSearch`, preceded by a characterisation test that pins both legs' candidate lists on a fixture corpus so ranking cannot drift. (R6) `README.md` routes + relaunch claim corrected; the stale `watchdog.ts:1-4` header and the two no-longer-verbatim "Extracted verbatim" headers fixed; unit tests for `auth.ts` with an injectable Page/fetch. Rules: no wire or log contract change; `npm run build && npm test` green per commit; `make test-local` once at the end; `make test-all` at the final gate. **Out of scope until decided:** §1 (span ceremony — changes the emitted span set the DuckDB surface reads), §6 (tier taxonomy — wire value), gating `/snapshot` + `/evaluate` behind a debug flag.

- 2026-09-27 (Maz, via Claude, second round): **the contract-touching clusters decided.**
  - **§1 span ceremony — GO**, as seam **R7** after R1–R6 land (a follow-on workflow run, not the current one). Order inside the seam: (1) a characterisation test that pins the exact ordered span set (name + attributes) emitted for every cascade path — tier-1 hit, tier-2 hit, tier-3 hit, relevance-floor refusal, VPN-gate skip, browser-down tier-2 skip, browser-down tier-3 skip, not-found — by driving `createResolver` with a capturing span sink; it must pass before any change. (2) The cascade returns a per-tier outcome record (`ran | skipped(reason) | hit | miss`) and ONE emitter writes the three tier spans from that record; the 17 empty `withSpan` calls and the two long "why the spans can't move" comments (cascade.ts:110-118, 145-155 in the note's numbering) go. (3) `searchAudio.ts` keeps only `relevanceScore` or folds into the cascade. The DuckDB / span-archive surface must see byte-identical rows; the characterisation test is the proof, and `make test-local`'s contract leg the second witness.
  - **§6 tier taxonomy — DEFERRED, explicitly not wontfix.** Maz: "I have never liked the tier taxonomy." Deferred only because splitting `resolution_method` from `candidate_source` on the wire moves the resolver↔orchestrator contract fixtures, the `resolve::*` types and the on-demand ranker/verdict inputs, and the payoff today is naming accuracy rather than a bug class. **Trigger to revisit:** the next `/play` or `/resolve/candidates` contract delta — the same delta already owes SURVEY item 12's residual (`kind: live_radio|podcast|on_demand` in the spec vs `live_radio|audio` on the wire). Do both in that one change.
  - **§7 `/snapshot` + `/evaluate` gating — scout first, then act (ready-for-agent as a report-first task).** Question: does anything in production call these two routes (BBC auth flow, challenge handling, deploy/verify scripts, the orchestrator)? `rg -n "snapshot|/evaluate" crates/ deploy/ resolver/src tools/` and the Pi's resolver access log over 30 days answer it. If nothing does, gate both behind `RADIOBOX_RESOLVER_DEBUG_ROUTES=1` (default off) in the same commit; if something does, report the caller and stop. Converting the remaining CSS selectors in `vpidExtraction.ts` / `auth.ts` to ARIA roles stays a separate, larger item.

- 2026-09-27 (Claude, workflow R1): **R1 landed.** New import-free `resolver/src/urls.ts`: `resolverPort()` (used by index.ts and the shim builder), `BBC_SOUNDS_SEARCH` (index.ts + vpidExtraction.ts), `LIVE_SHIM_ROUTE` (liveShimRoute.ts), `SHIM_URL_RE` (liveShim.ts), `liveShimUrl(stationId, feed)` (liveShimReopen.ts). `tests/unit/urls.test.ts` (4 tests) pins builder ↔ regex agreement and PORT override. Mutations: dropping the `?feed=ww` branch reds urls.test + liveShimReopen.test; breaking the regex reds urls.test; both restored byte-identically. `npm run build && npm test` green (783 + 18 contract), `contracts/` unchanged, size gate green. **Deferred:** the live-HLS/DASH bases stay owned by `tiers/tier2MediaSelector.ts` (env-read at module load, already the single source via `deterministicLiveDashUrl`; moving them buys nothing and the spec allowed leaving them).

- 2026-09-27 (Claude, workflow R2): **R2 landed.** New `resolver/src/fetchUtil.ts`: `errorMessage()` (replaces cascade.ts + tier1Rss.ts definitions, `browser.ts` `formatError` — output identical, so removed — and every inline `x instanceof Error ? x.message : String(x)`), and `fetchWithTimeout(url, {timeoutMs, headers?, turnId?, signal?, fetchImpl?, ...RequestInit}, consume?)` behind the 7 AbortController sites (airplaySidecar, vpn, liveShimReopen, mergedSearch, catalog/directory, catalog/programmesCrawler, resolver/brandEpisode), each keeping its timeout value, headers, method/redirect and error handling. The optional `consume` step keeps the timer armed while the body is read, because vpn.ts (`json()`) and directory.ts (`text()`) read the body inside their old timeout; the other five cleared it on headers and still do. `turnId` sets `X-Radiobox-Turn`; none of the 7 sites sent it, so none pass it. New `resolver/src/vpnGate.ts` `ensureVpnReady(getVpnReadiness)`, called by cascade.ts (`deps.getVpnReadiness`) and playRoute.ts. Tests: `tests/unit/fetchUtil.test.ts` (6: errorMessage, timeout → AbortError, turn header, caller-signal + method pass-through, timeout armed across consume, ensureVpnReady). Mutations: a no-op timer reds 2 fetchUtil tests + airplaySidecar `/session` budget + programmesCrawler timeout; dropping the turn header reds its test; restored byte-identically (cmp). `npm run build && npm test` green (789 + 18 contract), `contracts/` unchanged, size gate green. **Still open (no timeout today, adding one is a behaviour change):** schedules.ts:74, liveShim.ts:108/142/148, tier2MediaSelector.ts:247, tier1Rss.ts:66 — tier1Rss/tier2 hand-set `X-Radiobox-Turn` and would move to `fetchWithTimeout({turnId})` when they get a timeout.
- 2026-09-27 (Claude, workflow R3, retry after critic rejection): **R3 landed.** New `resolver/src/errorMapping.ts`: `errorHandlerFor(mapping)` is the one error handler, attached per route via Fastify's route-level `errorHandler` option (route-scoped, as the spec allowed, so each `register*` stays self-contained for tests); the mapping is keyed on `ResolverError.kind` (`tried` only for `tier_exhausted`) and the fatal-Chromium recovery check. Seven named mappings reproduce the per-route differences exactly: `browser` (502 `{error}` + recovery exit), `onDemand` (+ `ResolveNotFoundError` → 404, unlogged), `search` (502 `{error: err.message}`, no recovery), `resolve` (503 `browser_unavailable` / `ResolverError` / 502 `upstream_bad`), `playback` (no recovery), `schedules` (`{kind, message}`, never `tried`; else 500 internal), `internal` (500 `String(err)`). Fastify's own pre-handler errors (`validation`, `FST_ERR_*`) are rethrown to the default handler, as the old try/catch never saw them. Deleted: `browserErrorResponse`, `withRecovery`+`errorPayload`, `mapPlaybackError`, the `/schedules` inline mapping and the 9 `500 {kind:'internal'}` catches. Critic finding addressed: the index.ts browser routes (/navigate, /snapshot, /action, /search, /evaluate, /resolve/on-demand) moved verbatim (diffed line-for-line against the parent, only a trailing blank differs) into `browserRoutes.ts` `registerBrowserRoutes(app)`, which index.ts and the test both call. `tests/unit/routeErrorMapping.test.ts` (165 cases) hits all 21 routes × 7 error classes (plain, fatal Chromium, ResolverError unknown/tier_exhausted with and without `tried`, ResolveNotFoundError, non-Error throw) + on-demand resolution-step failures + no-candidates 404 + 10 pre-handler rejections (validation, invalid JSON), snapshotting status, raw body, recovery-exit calls and non-access log lines; the snapshot was written on the move-only tree (catches intact) and passes unchanged after. Mutations (each restored, `cmp`-verified): drop on-demand errorHandler → 15 red; drop /navigate's → 8 red; remove pre-handler passthrough → 9 red; give /schedules `tried` → 2 red; add recovery to `search` → 1 red. `npm run build && npm test` green (954 + 18 contract), `contracts/` unchanged, size gate green. **Left as-is (recorded, behaviour changes):** `/search`, `/play`, `/play/chosen` still get no browser recovery; `/volume/host`'s zone-dependent `amixer_failed`/`airplay_sidecar_failed` catch, `/login` 400 and `/status` 503 stay inline (not among the 4 mappings + 9 blocks); liveShimReopen's `kind:'internal'` result objects are not HTTP responses and stay.
- 2026-09-27 (Claude, workflow R4): **R4 landed.** New `resolver/src/catalog/snapshotRefresher.ts`: `REFRESH_INTERVAL_MS`/`REFRESH_MAX_AGE_MS` (once), `isNonEmptyString` (replaces directory.ts, programmesIndex.ts, programmesCrawler.ts copies), `defaultSnapshotPath(envVar, fileName)` (behind both modules' existing zero-arg wrappers), `RetryPolicy` with `flatRetryPolicy(ms)` / `backoffRetryPolicy(baseMs)` + `backoffDelayMs`, and abstract `SnapshotRefresher<T, S>` owning cache/source/lastFetchAt/failures, `entries`/`getSource`/`replace`, the self-rearming ticker (per-class tick-error log prefix preserved) and the 24 h-gated `tick()` → abstract `refresh()` (the load). `CatalogRefresher` = flat 60 s policy + its old tick body as `refresh()`; `ProgrammesIndexRefresher` = 5 m backoff policy, keeps `running`, snapshot-only `warm()` and the background kick before `super.start()`. Public API and log strings unchanged; existing catalog tests untouched. `tests/unit/snapshotRefresher.test.ts` (23: constants, isNonEmptyString, env/cwd path, both policy tables, replace-in-place/getSource, max-age gate, flat and backoff rearm cadence with fake timers incl. a thrown tick). Mutations (restored by copy): backoff without doubling → 7 red (incl. programmesCrawler backoff test); max-age gate removed → 3 red (incl. catalogRefresher); flat policy always hourly → 3 red. `npm run build && npm test` green (977 + 18 contract), `contracts/` unchanged, size gate green. **Deferred:** none.
- 2026-09-27 (Claude, workflow R5): **R5 landed.** `mergedSearch.ts` now has one generic `searchCorpus(entries, name, {compare, toCandidate})` (best `scoreTitle` token match via `bestTokenIn`, HIGH_CONFIDENCE → that candidate alone, else token-best if >0 + at most one phonetic assist, deduped by PID); `tier1Search` keeps only its raw-PID passthrough and calls it with `compareCatalogEntries` (freshness) + `toCandidate`; `programmesIndexSearch` keeps its PID/empty early-out and calls it with `compareIndexEntries` + `toIndexCandidate`. `bestTokenMatch` (behind `catalogMatch`) is `bestTokenIn(catalogCache, …)`. The two legs' only real differences (short-circuit is the caller's, tie-break, candidate shape/`source:'tier3'`) are now the parameters. `tests/unit/mergedSearchCharacterisation.test.ts` pins both legs' full ordered candidate lists (pid/title/href/source/phonetic) over a 16+16 fixture corpus × 31 queries (inline expected); it passes on the pre-refactor code (HEAD + test-only `__searchLegsForTest` export) and after. Mutations (restored, `cmp`-verified): freshness tie-break → 0, phonetic distance +1, dedupe removed, index PID tie-break inverted — each reds the characterisation test. `npm run build && npm test` green (978 + 18 contract), `contracts/` unchanged, size gate green. **Deferred:** the Rust `spotify/search_phonetic.rs` matcher (out of scope); `source:'tier3'` labelling untouched (§6).

### 2026-09-27 — R6 landed (README + stale headers + auth.ts unit tests)

- `resolver/README.md`: dropped the false "no in-process relaunch" and the nonexistent `/playback/*` routes; now lists the real routes (`/play`, `/play/chosen`, `/pause`, `/unpause`, `/stop`, `/state`, `/seek`, volume/zone/schedules, browser-control, catalog/programmes/live-shim, login/health/status) and describes `scheduleBrowserRecovery`; points at `contracts/resolver/` for shapes.
- `watchdog.ts` / `watchdogRespawn.ts` headers: backoff (WATCHDOG_BACKOFF_MS) instead of rate-limit; "extracted verbatim" -> "originally split out ... since evolved"; decompose-oversized-source-files reference kept.
- `auth.ts`: `login(page: LoginPage, email, password, navigate = gotoDomContentLoaded(page))` with `LoginPage = Pick<Page, url|locator|getByRole|waitForLoadState|waitForURL>`; selectors untouched. New `tests/unit/auth.test.ts` (5 tests: already-signed-in short-circuit, full sign-in sequence, wrong credentials -> 20 s waitForURL timeout, email/password field timeouts).
- Tests: `npm run build && npm test` green (983 + 18 contract); `contracts/` unchanged; size gate pass. RED first (`page.goto is not a function` before the port existed).
- Mutation: removing the already-signed-in `return` reds the short-circuit test; swallowing the final `waitForURL` rejection reds the wrong-credentials test; both restored byte-identically (cmp) and green.
- Deferred: converting the auth.ts CSS selector lists to ARIA roles (separate item).

### 2026-09-27 — R7 landed (tier spans from one per-tier plan)

- New `resolver/src/resolver/tierSpans.ts`: `runTiers(plan)` is the only writer of `resolver.tier1|2|3` in `src/resolver/`. A plan is an ordered list of `[tier, entry]`; an entry is a static record (`skip(reason)` / `miss(reason)` / attrs), a `TierRun {attrs, run}` whose work runs INSIDE that tier's `withSpan` (real `dur_ms`), or a function of the walk so far (`{result, failure}`) returning either. A run failure doesn't stop the walk (later entries pick their skip reason from it); an entry that throws aborts the walk with no further spans (VPN gate on the tier3 path, failed search on `searchAudio`). The 17 empty `withSpan` calls (cascade.ts 15, index.ts 2) and the "why the spans can't move" comments are gone; the cascade maps `walk.failure` to `tried`/`tier_exhausted` after the walk, byte-identical messages.
- `searchAudio.ts` kept as is (the merged-search log helper + `relevanceScore`): `tests/unit/searchAudioLog.test.ts` imports it directly and folding it would mean editing that test.
- Characterisation first: `tests/unit/cascadeSpanCharacterisation.test.ts` (24 cases: live tier2 hit/timeout-rule/forced-ww miss/unknown station; tier1 hit, miss w/ reason, plain miss, definitive 404; tier3 browser hit, brand-json hit, json-miss→browser→tier2 miss, tier3 miss, browser-down in tier3, VPN-down on tier3 path; search → tier1/tier3 candidate, relevance floor no_candidates/no_relevant_candidate, VPN and browser gate skips; searchAudio win/short-circuit/miss/throw). Pins ONE ordered event log of spans `[stage, attrs, ok]` interleaved with stubbed work calls, deep- AND byte-equal (key order), plus `dur_ms` ≥ work delay on each running tier. No `span.ts` edit needed — `runWithTurnId` already takes the sink. Passed 24/24 on the pre-change cascade.ts/index.ts (restored via `jj restore` against the finished test) and after.
- Mutations (tierSpans.ts, restored by copy, `cmp`-verified): suppress `tier1_path` static spans → 5 red, diff names the missing `skip_reason: "tier1_path"` span; swap `skip()` key order → 22 red; swap `miss()` values → 2 red.
- `npm run build && npm test` green (1009 + 18 contract), `contracts/` unchanged, size gate green.
- Not in scope/untouched: the other `withSpan('resolver…')` sites outside `src/resolver/` (non-tier stages). Note the spec's "tier-1 miss → tier-2 hit" / "tier-2 miss → tier-3 hit" paths don't exist in this cascade (a candidate goes tier1-only or tier3→tier2); the test pins the paths that do.

### 2026-09-27 — DBG landed (§7 scout: `/snapshot` + `/evaluate` gated behind RADIOBOX_RESOLVER_DEBUG_ROUTES)

- **Caller table** (`rg -n "/snapshot|/evaluate" crates/ deploy/ tools/ scripts/ resolver/src resolver/tests docs/ Makefile`, catalog/insta/render hits ignored):

  | Caller | Kind |
  |---|---|
  | `crates/radiobox-orchestrator/tests/level0_resolver.rs` l0_03/l0_04 (`/snapshot`) | live-infra test, `skip_if_no_infra!`, hits the VM |
  | `resolver/tests/integration/bbc-sounds.integration.test.ts` (`/snapshot`, `/evaluate`) | `describeLive`, VM |
  | `resolver/tests/unit/routeErrorMapping.test.ts` | in-process, real `registerBrowserRoutes` |
  | `resolver/tests/unit/routes.test.ts` | in-process, registers its OWN inline copies of the routes (not the real app), so the gate does not touch it |
  | production code (orchestrator, auth/challenge flow, deploy/verify scripts, tools/) | **none** |

  The known list was right; the one correction is that routes.test.ts never builds the real app.
- **Pi traffic (read-only):** the `radiobox-resolver` container restarted 2026-09-27 18:47, so `podman logs --since 720h` only covered about 4 h (4074 lines, 1895 of them `/health`, no /snapshot or /evaluate). Loki on the NAS, queried from the Pi, `{unit="radiobox-resolver.service"} |~ "\"url\":\"/(snapshot|evaluate)"` over 30 days (2026-08-28 → 2026-09-27): **0 matches** across 1.93 M lines scanned (for scale, about 15.6 k `/health` lines/day). Nothing on the Pi was changed.
- **Gate:** `index.ts` reads `RADIOBOX_RESOLVER_DEBUG_ROUTES === '1'` once, next to PORT/HOST, and passes `registerBrowserRoutes(app, { debugRoutes })`. When the gate is off, the two routes are not registered and Fastify answers its normal 404. The other browser routes are unchanged. Deploy: `RADIOBOX_RESOLVER_DEBUG_ROUTES={{ resolver_debug_routes }}` in resolver.env.j2 with no default. The value is `"0"` in all.yml (so the Pi stays off) and `"1"` in laptop_vms.yml and ci_vms.yml, which keeps level0 and the integration tests working once the VM is redeployed. README has one line on how to enable the routes. routeErrorMapping.test.ts passes `{ debugRoutes: true }` (fixture plumbing only; the snapshot is unchanged).
- **Tests:** new `tests/unit/debugRoutes.test.ts` (3 tests: on → both routes served; off → both 404; off → /navigate, /action, /search and /resolve/on-demand still registered). It was RED first: "expected 502 to be 404" with the gate off. `npm run build && npm test` is green (1012 + 18 contract), `contracts/` is unchanged, the size gate passes and the `deploy/_lib/tests` unittest passes.
- **Mutation:** I forced the `/evaluate` guard to `true`, which reds the off-test ("expected 200 to be 404"). Restored by copy (`cmp` identical), green again.
- **Deferred / note:** the VM only gets the flag on the next `deploy-vm`. Until then, a VM running an image built from this commit without a re-rendered env would 404 l0_03/l0_04. `make test-all` does NOT deploy, so run `make deploy-vm` before the VM leg.
