# Resolver: duplication clusters — span ceremony, twin refreshers, twin search legs, 4x error mapping, 4x live-shim URL

Status: ready-for-human (triaged 2026-09-13) — a refactor programme, not a bug: needs a go/no-go and a sequencing call against `SURVEY.md` before any of it is dispatched. Note 03 is now half-done and loop-able; the survey's cross-cutting observation (pure decision core + thin driver) is the pattern the `bbc-episode-*` changes used for `decide_episode_play` / `episode_step` / `episode_topic`, so 05 has fresh in-repo precedent.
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
