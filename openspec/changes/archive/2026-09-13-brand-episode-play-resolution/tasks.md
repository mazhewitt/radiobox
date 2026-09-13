# Tasks

## 1. Brand → playable VPID module

- [x] 1.1 New `resolver/src/resolver/brandEpisode.ts` exporting
  `resolveBrandEpisodeVpid(brandPid: string): Promise<{ vpid: string; episodePid: string; title: string } | null>`.
- [x] 1.2 Step one: `GET <PROGRAMMES_BASE>/programmes/<brandPid>/episodes/last.json`.
  Non-200 → `null` (the 404 body is HTML, so status is checked before parsing). Take
  `broadcasts[0].programme`; empty/absent → `null`.
- [x] 1.3 Playability gate on that child: `is_available_mediaset_pc_sd === true`, and
  `available_until` either absent/null or a parseable date in the future. An absent
  `available_until` must NOT reject (BBC omits it for no-expiry entries — `b08zxctj`).
- [x] 1.4 Step two: `GET <PROGRAMMES_BASE>/programmes/<childPid>/playlist.json`. Non-200 or
  `defaultAvailableVersion == null` → `null`. Otherwise the VPID is
  `defaultAvailableVersion.pid`.
- [x] 1.5 Both requests carry an `AbortController` timeout, env-overridable via
  `RADIOBOX_PROGRAMMES_TIMEOUT_MS` with the same parse-or-default shape as
  `RSS_PROBE_TIMEOUT_MS` in `mergedSearch.ts`. Base URL overridable via
  `RADIOBOX_PROGRAMMES_BASE_URL` (default `https://www.bbc.co.uk`), trailing slash stripped.
- [x] 1.6 Every throw, timeout, abort or unexpected shape collapses to `null`. The function
  never rejects.

## 2. Cascade wiring

- [x] 2.1 In `resolveAudioByCandidate` (`resolver/src/resolver/cascade.ts`), for a
  `source: "tier3"` candidate whose href matches `^/sounds/brand/([a-zA-Z0-9]+)$`, attempt
  `resolveBrandEpisodeVpid` after `ensureVpnReady` and BEFORE `ensureBrowserReady` /
  `getPage()`.
- [x] 2.2 On a hit, emit the `resolver.tier3` span with `outcome: "win"` and
  `vpid_source: "programmes_json"`, then call Tier 2 `resolveOnDemand(vpid, title)` and
  return with `programme_id` set to the **brand** candidate's `programme_id`.
- [x] 2.3 On `null`, fall through to `ensureBrowserReady` + browser VPID extraction exactly
  as today, and tag that span `vpid_source: "browser"`.
- [x] 2.4 Exactly one `resolver.tier1`, one `resolver.tier2` and one `resolver.tier3` span
  on every path through the function — unchanged from today, including the failure paths.
- [x] 2.5 Non-brand hrefs and `source: "tier1"` candidates issue no `/programmes` request.

## 3. Tests (TDD — red first)

- [x] 3.1 `resolver/tests/unit/brandEpisode.test.ts` over a stubbed `global.fetch`: happy
  path; last.json 404; empty `broadcasts`; `is_available_mediaset_pc_sd: false`; expired
  `available_until`; **null `available_until` still playable**; playlist 404; playlist
  `defaultAvailableVersion: null`; fetch throwing; timeout.
- [x] 3.2 In `resolver/tests/unit/resolverModule.test.ts`: a brand candidate resolves via
  the JSON path — asserting `getPage` was never called, Tier 2 received the playlist VPID,
  the result carries the brand `programme_id`, and the tier3 span has
  `vpid_source: "programmes_json"`.
- [x] 3.3 Same file: the JSON path returning null falls through to browser extraction, and
  the existing `/sounds/play/…` candidate tests are unaffected (no `/programmes` fetch).
- [x] 3.4 A brand candidate with a not-ready browser now resolves via JSON instead of
  raising `browser_unavailable`; a `/sounds/play/…` candidate with a not-ready browser
  still raises it.
- [x] 3.5 Each test must be verified genuinely red before the fix — a test that passes with
  the change reverted is not evidence.

## 4. Close-out

## 3b. Review findings (critic pass, 2026-07-28)

- [x] 3b.1 **The tier3 span did not measure the JSON lookup.** `resolveBrandEpisodeVpid`
  was awaited before `withSpan` opened, so the span wrapped an empty callback and reported
  `dur_ms ≈ 0` — correct stage, outcome and count, but blind to the new path's real cost.
  Both routes now run inside one span callback. Guarded by a timing test
  ("measures the brand JSON lookup inside the tier3 span"), verified red against the old
  placement (`expected 0 to be greater than or equal to 30`).
- [x] 3b.2 Browser-readiness failure still surfaces as 503 `browser_unavailable`, not
  `tier_exhausted`, now that the gate sits inside the span callback — explicit rethrow.
- [x] 3b.3 Timeout default lowered 3000 → **1500 ms**. It is paid twice in series before
  the browser fallback starts, so the default now bounds the wasted time at 3 s rather
  than 6 s on a reachable-but-hung API.
- [x] 3b.4 `BRAND_HREF_RE` de-duplicated into `resolver/src/soundsHref.ts`, imported by
  both `cascade.ts` and `mergedSearch.ts`, instead of two copies that could silently drift.
- [x] 3b.5 Added the missing tier1 regression: a tier1 candidate with the PRODUCTION
  `/sounds/brand/<pid>` href (which is what `toCandidate` actually builds) must never
  consult the JSON path. Previously only `/sounds/play/…` tier1 fixtures existed, so the
  `source === 'tier1'` early return held by code-reading alone.
- [x] 3b.6 Added coverage for an unparseable `available_until` (fails open, deliberate)
  and for the brand-pid title fallback, previously unexecuted lines.
- [x] 3b.7 Dismissed, pre-existing and out of scope: on the browser path a not-ready
  browser yields no `resolver.tier2` span at all. That predates this change (the gate has
  always thrown before the tier2 span) and fixing it means changing an error path this
  change deliberately leaves byte-identical. File separately against the "uniformly across
  all entry points" requirement. **Filed 2026-09-13** as
  `.scratch/resolver-tier2-span-missing-when-browser-not-ready/01-browser-not-ready-emits-no-tier2-span.md`
  (ready-for-agent).

## 4. Close-out

- [x] 4.1 `make test-local` green (exit 0, re-run after the review fixes);
  `openspec validate --strict brand-episode-play-resolution` passes; `npm run typecheck`
  clean; 407 resolver unit tests pass.
- [x] 4.2 Latency measured **from inside the resolver container's `bbc` netns on the dev
  VM** (the number that matters — the laptop's 120 ms is not the deployed path):
  `last.json` + `playlist.json` complete in **240 / 318 / 459 ms** across three runs, cold
  first. Compare with the 5–15 s browser search this replaces. Worst case on a hung API is
  now 2 × 1500 ms before the browser fallback begins.
- [x] 4.3 Verify end to end on the dev VM: a brand-href candidate ("play PM") plays.
  **Closed 2026-09-13 on prod evidence, which is stronger than a VM check:** Loki holds
  11 Pi turns in the last 90 days with `resolver.tier3 outcome=win vpid_source=programmes_json`
  (395–589 ms), each followed by `resolver.tier2 outcome=win` and
  `resolver.mpv.first_playing ok=true` (~3.7–3.9 s) — the brand path is playing audio in the
  house. Plus the direct VM play under 5.11 below.
- [x] 4.4 Update `.scratch/search-improvements/07-sounds-exclusives-catalog.md` — task zero
  done, next step is sizing the A–Z difference against `podcasts.json`.
  Already done 2026-07-28 (the file records task zero AND the sizing as done, and the
  programmes index shipped as `2026-07-28-sounds-programmes-index`); the issue now lives at
  `.scratch/search-improvements/archive/07-sounds-exclusives-catalog.md`. Ticked 2026-09-13.

## 5. children.json fallback (2026-07-28, from the step-2 playability measurement)

Measured over a 300-brand sample: the shipped `last.json` path succeeds only
**65.3%** of the time. `episodes/last.json` returns the last *broadcast*, and
podcast-native brands were never broadcast — 82 of the 104 failures. Adding a
`children.json` fallback takes it to **95.7%**.

- [x] 5.1 `resolveBrandEpisodeVpid` falls back to
  `GET /programmes/<brand>/children.json` whenever the `last.json` step fails to
  name a usable playable child — non-200, transport failure/timeout, unparseable
  body, empty `broadcasts`, or a child failing the playability gate.
- [x] 5.2 A failure of the *playlist* step does NOT trigger the fallback; that
  child is already the right answer.
- [x] 5.3 Same playability gate on children (`is_available_mediaset_pc_sd === true`
  plus the existing `available_until` rule) — reuse `isPlayable`, don't restate it.
- [x] 5.4 Pick rule: greatest recency signal, each child resolving to ONE signal by
  the priority `available_until` → `actual_start` → `first_broadcast_date`. No
  parseable signal anywhere → first in document order, documented as **arbitrary**.
  `children.json` is ordered reverse-alphabetically by title, not by recency —
  `Today` only looked date-ordered because its episode titles are dates.
- [x] 5.5 Page 1 only. No sort parameter is honoured (`order=` / `sort=` /
  `sortdirection=` all ignored; `episodes/player.json` and `episodes/next.json`
  404). Accepted limitation: ~20 of 91 recoverable brands exceed one page and get
  the best of an arbitrary 50-title slice.
- [x] 5.6 Never rejects — unchanged outer contract.
- [x] 5.7 Timeout comment updated: the miss path is now three serial requests, so
  the bound before the browser fallback is 4.5 s, not 3 s.
- [x] 5.8 Tests, each red first: no-broadcasts → fallback → playlist on the chosen
  child (URLs asserted in order); unplayable last.json child → fallback; transport
  failure/timeout of last.json → fallback still attempted; each of the three
  recency signals deciding; priority between them; arbitrary-fallback case; no
  playable children → null and no playlist fetch; children.json non-200 → null;
  `total` > page size → exactly one children request; playlist-failed → children
  never fetched; existing happy path unchanged. No absolute date literals.
- [x] 5.9 `make test-local` green; `npm run typecheck` clean; `openspec validate
  --strict` passes; critic pass addressed.
- [x] 5.10 Verified against the LIVE BBC API by importing the real module (not a
  stub): `p0g9wbvb` The Allusionist → vpid `p0jyg89z` "Singlish" (129 ms),
  `p03bh1pc` A Bach Pilgrimage → `p03bh1rh` (65 ms), `b006qmtp` The Archive Hour
  → `b00x2xd3` (59 ms) — all three previously missed. `b006qskw` PM (194 ms) and
  `b006qj9z` Today (146 ms) still win via `last.json`, today's episode, so the
  fallback does not disturb the broadcast path.
- [x] 5.11 Outstanding, needs a human: play one recovered brand end to end on the
  dev VM ("play the allusionist") to confirm the vpid drives MediaSelector and
  audio comes out — the module-level check above stops at the vpid.
  **Done 2026-09-13 on the dev VM:** `/programmes/p0g9wbvb/episodes/last.json` returns
  `broadcasts: []` (so this IS the children.json recovery path); `POST /play/chosen` with the
  tier3 brand candidate returned `state: playing, episode_pid: p0jyg7vb` ("Singlish"), `/state`
  4 s later showed `mediaTime` advancing (duration 1735 s), then `/stop`. The vpid drove
  MediaSelector and mpv reached playing.
