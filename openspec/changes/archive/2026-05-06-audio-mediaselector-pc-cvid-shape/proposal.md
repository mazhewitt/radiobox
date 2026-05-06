## Why

The on-demand audio path identifies the right brand for any name the user gives (verified by the `unify-play-tools` ranker against UTM 2026-05-06: PM → `b006qskw`, The Kitchen Cabinet → `b01klvhq`) but fails to play most of them. Today the resolver's `resolveChosenCandidate` calls MediaSelector with `mediaset/apple-ipad-hls/vpid/<vpid>`, which BBC rejects with `selectionunavailable` for nearly every on-demand brand episode. The user gets "Sorry I could not resolve that BBC audio" for PM, Today, More or Less, FOOC, The Rest is History, and any non-curated brand whose latest episode hits this code path.

The `non-rss-brand-playback-spike` (archived 2026-05-06) tested two questions: (1) is there an authentication path for the existing mediaset, and (2) is there a different mediaset that doesn't need auth. The answer to (1) was no — every captured token returns `tokeninvalid`, and BBC's web player itself uses cookie-based same-origin auth, not header-bearing tokens. The answer to (2) was yes: `mediaset/pc/cvid/urn:bbc:pips:pid:<vpid>` (the shape the BBC web player uses) returns HTTP 200 anonymously to UK-eligible IPs and yields signed time-limited URLs that mpv plays with no cookies, no headers, no config. Layer-1/2 probes (2026-05-06 explore session) confirmed this works for 7/7 brands tested (5 no-RSS, 2 RSS-having) and a 28+ minute mpv burn ran clean inside the resolver container.

A second, simpler win comes out of the same investigation: many curated podcast brands have public RSS feeds (`https://podcasts.files.bbci.co.uk/<id>.rss` returns 200) that the merged-search step in `unify-play-tools` only finds when the brand is in the small hand-curated catalog. Probing RSS at merge time for Tier 3 brand candidates promotes those whose feeds exist to `source: "tier1"` automatically — playing them via cheap RSS instead of the heavier MediaSelector path, and bringing the implementation into line with what the `unify-play-tools` proposal text said all along.

## What Changes

- **Resolver — MediaSelector URL shape:** [`resolver/src/tiers/tier2MediaSelector.ts`](resolver/src/tiers/tier2MediaSelector.ts) `resolveOnDemand` switches from `https://open.live.bbc.co.uk/mediaselector/6/select/version/2.0/format/json/mediaset/apple-ipad-hls/vpid/<vpid>` to `https://open.live.bbc.co.uk/mediaselector/6/select/version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:<vpid>/format/json/cors/1`. No `Authorization` header, no cookies. The response shape (`media[].connection[].href`) is unchanged; the existing `pickLiveStreamUrl`/`firstPlayableHlsUrl` selectors continue to work.
- **Resolver — RSS-promote-at-merge:** [`resolver/src/mergedSearch.ts`](resolver/src/mergedSearch.ts) (or equivalent merge step) probes `https://podcasts.files.bbci.co.uk/<id>.rss` in parallel for every Tier 3 candidate whose href is `/sounds/brand/<id>` and whose programme_id isn't already in the Tier 1 leg. Probes are HEAD with a short timeout. Successes promote the candidate's `source` to `tier1`; failures leave it as `tier3` (the new MediaSelector path will serve it). Probe outcomes are deduped against the Tier 1 leg's PIDs so we don't add duplicates.
- **Resolver — VPID extraction stays unchanged but is documented:** the existing `resolveOnDemand` page-navigation step extracts a `playable_item` VPID from the play page's embedded JSON. That VPID is *different* from the URL slug VPID on the brand page (`page_vpid` vs `media_vpid`) — only `media_vpid` works in MediaSelector. Today's code already does this correctly; the change documents it explicitly so future refactors don't accidentally collapse the two.
- **Resolver — observability:** when MediaSelector returns a non-success result, the resolver SHALL log the request's `mediaset`, the `result` field from BBC's response (e.g. `tokeninvalid`, `selectionunavailable`), and the VPID. Today's failure path elides these and returns only the human-facing `selectionunavailable` text, which obscured the wrong-mediaset bug for months. Surfacing them makes the next BBC API change observable.
- **Eval / integration tests:** add live-integration cases for `play_audio` against UTM that assert successful playback for PM, Today, More or Less, The Kitchen Cabinet. The first three currently fail with `selectionunavailable`; this change must turn them green.
- **No browser-playback fallback:** the spike ruled out option B (route brand candidates through chromium's web player). Option D (this change) handles the previously-failing cases without touching the browser-playback path. The `/playback/*` endpoints stay where they are, used only by their existing live-radio callers.

## Capabilities

### New Capabilities

_None._

### Modified Capabilities

- `content-resolution`: enforce the existing "Resolver MediaSelector shape for on-demand audio is the pc/cvid form" requirement (added by the spike, not yet enforced). Add a scenario under "Tier ordering by content type" describing the RSS-promote-at-merge step. Add a new requirement for MediaSelector failure observability.

## Impact

- **Code:**
  - [`resolver/src/tiers/tier2MediaSelector.ts`](resolver/src/tiers/tier2MediaSelector.ts) — change `resolveOnDemand`'s URL builder; remove the now-stale `MEDIA_SELECTOR_BASE_URL` constant if it was for the legacy shape; surface the request's mediaset in error responses.
  - [`resolver/src/mergedSearch.ts`](resolver/src/mergedSearch.ts) — add the parallel RSS HEAD probe for Tier 3 brand candidates; promote on 200; merge with the Tier 1 leg by PID.
  - [`resolver/src/resolveRoute.ts`](resolver/src/resolveRoute.ts) — extend the `kind: "audio"` log line with the merged metrics (`tier3_brands_probed`, `tier3_brands_promoted`).
  - Possibly [`resolver/src/tiers/tier1Rss.ts`](resolver/src/tiers/tier1Rss.ts) — confirm graceful "no items" return on a missing/bogus RSS feed (was a footnote on `unify-play-tools` task 6.4 that turned into "trust the catalog"; now it actually matters since merge-time probe can encounter brand IDs without feeds).
  - No changes in `radiobox-orchestrator/`. The orchestrator is unaffected — it sees the same `Resolved` / `PlaybackEnvelope` shapes.
- **APIs / external surface:**
  - The resolver's outbound MediaSelector request shape changes. No public contract change.
  - The resolver's structured log line for `kind: "audio"` requests gains `tier3_brands_probed` and `tier3_brands_promoted` fields. Backwards-compatible additions.
- **Tests / fixtures:**
  - Resolver unit: a new test for the merge step's RSS probe (mocked HTTP; assert promoted candidates carry `source: "tier1"`); a new test asserting `resolveOnDemand` builds the pc/cvid URL.
  - Resolver integration (UTM): live test cases for `{ kind: "audio", name: "PM" }`, `{ name: "today" }`, `{ name: "more or less" }`, `{ name: "the kitchen cabinet" }`; assert HTTP 200 with `tier: "tier3"` (or `"tier1"` for the RSS-having brands) and `state: "playing"`. These currently fail; after the change they pass.
  - Voice eval corpus: extend `crates/radiobox-voice/tests/eval_corpus.rs` (or equivalent) to cover the same names so the voice-intent layer stays aligned.
- **Deployment:** resolver container rebuilt and deployed via the existing Ansible flow (`make deploy-utm`). No infra changes; no env-var changes.
- **Dependencies:** none added/removed. Builds on `unify-play-tools` (the merged-search step is the entry point for the RSS-probe addition) and the archived `non-rss-brand-playback-spike` (which decided the URL shape). Pre-production: no compatibility shim needed for the legacy `apple-ipad-hls`/vpid path; cut cleanly.
