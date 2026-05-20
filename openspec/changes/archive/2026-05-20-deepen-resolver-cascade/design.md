## Context

The Radiobox resolver (`resolver/` — Node/TypeScript on the Linux VM) implements a tiered content-resolution cascade that turns voice-derived queries (`"Radio 4"`, `"Desert Island Discs"`) into BBC stream URLs. The cascade is described as one coherent thing in `openspec/specs/content-resolution/spec.md`, but the implementation lives in two places:

- `resolver/src/playRoute.ts:325-464` — `resolveToContentRef`, `resolveLiveRadio`, `resolveOnDemand`, `resolveChosenToContentRef`, `pickBestCandidate`, span emission inline.
- `resolver/src/resolveRoute.ts:99-207` — `resolveLiveRadio`, `resolveOnDemandSingleCall`, `resolveChosenCandidate`, `scoreTitle`, `pickBestCandidate` (a second copy), no span emission.

The duplication has already produced drift. Observable bugs today:

- `playRoute` emits `resolver.tier1/2/3` spans (including `skip_reason` for skipped tiers); `resolveRoute` emits none — so `/resolve` and `/resolve/chosen` are tracing-blind.
- `playRoute` calls `getCookieHeader('https://www.bbc.co.uk')`; `resolveRoute` calls `getCookieHeader()` with no host hint. Whichever happens to be correct, one of them is wrong by accident.
- `scoreTitle` is defined in `resolveRoute.ts` and re-imported from `playRoute.ts` — but `pickBestCandidate` is defined twice (lines 18-30 in `playRoute.ts`, lines 51-63 in `resolveRoute.ts`). A scoring tweak silently misses one site.

The cascade is also only testable end-to-end through HTTP. There is no module to inject stubs into. `resolver.test.ts` today tests `resolveOnDemand(page, candidate)` — the VPID-extraction helper — not the cascade.

Separately, `resolver/src/browserPlayback.ts` (in-browser `<audio>`-element control via Playwright) has no live caller after slice 6 — mpv is the canonical playback path. The file remains wired in through `playback.ts:1513-1522` re-exports and the `PlaybackControlNotFoundError` handler in `index.ts:223`. These exist purely as legacy weight.

This change is a Phase 3 structural deepening: collapse the cascade into one deep module behind a small interface, delete the dead browser-playback path, and bring the code into alignment with the spec's own vocabulary.

## Goals / Non-Goals

**Goals:**

- A single `Resolver` module owns the T1→T2→T3 cascade. Both routes (`playRoute`, `resolveRoute`) call it; neither re-implements it.
- The cascade is unit-testable in isolation with stubbed dependencies — no Playwright, no real BBC HTTP, no real VPN check.
- `resolver.tier1/2/3` spans are emitted uniformly for every cascade entry, including skipped tiers with `skip_reason`. This fixes the existing `/resolve` tracing gap.
- All public HTTP contracts are unchanged: `/resolve`, `/resolve/candidates`, `/resolve/chosen`, `/play`, `/playback/*` response shapes are byte-identical to today.
- Dead browser-playback code is removed cleanly — no `--deprecated` shims.

**Non-Goals:**

- Splitting `playback.ts` (the 1526-line mpv god-module). That is a separate deepening proposal.
- Refactoring the watchdog respawn path. Separate proposal.
- Adding typed browser-status returns from `browser.ts`. Separate proposal.
- Renaming "tier3" (which is actually "browser-assisted VPID extraction handed off to tier2"). Out of scope — the spec uses tier1/2/3 vocabulary and changing it requires updating the spec first.
- Any change to the merged-search algorithm, the deterministic-clear short-circuit logic, or candidate scoring. The Resolver lifts these into one place; their behaviour is preserved exactly.

## Decisions

### D1: Single tagged-union method, not three explicit methods

```ts
type ContentQuery =
  | { kind: 'live_radio'; name: string }
  | { kind: 'audio_search'; name: string }
  | { kind: 'audio_candidate'; candidate: Candidate }

interface Resolver {
  resolveContent(query: ContentQuery): Promise<Resolved>
  searchAudio(name: string): Promise<MergedSearchResult>
}
```

**Why:** Tightest interface. Three on-demand call sites today (`/resolve`, `/resolve/chosen`, `/play`) each take a slightly different input shape — `name + kind` vs `Candidate` — but they all want the same `Resolved` back. A tagged union expresses "one cascade, three entry shapes" honestly. Adding a fourth entry shape (e.g. "resolve by VPID") later means one new variant, not a fourth method.

**Alternatives considered:**

- *Three methods (`resolveLive` / `resolveAudioByQuery` / `resolveAudioByCandidate`)* — more readable at the call site but the implementations share so much (VPN gate, browser gate, span emission, error mapping) that they would internally dispatch on a tag anyway. Better to expose that tag.
- *Two methods, live vs audio* — splits the natural axis but the audio variant still needs a union, so we end up with one explicit method and one tagged-union method.

**Trade-off:** Route handlers do one shape-shift to build the `ContentQuery` instead of calling a specific method. That shape-shift is trivial (three lines) and means the Resolver owns the dispatch — the right place for it.

### D2: `searchAudio()` belongs behind the Resolver

`POST /resolve/candidates` returns search candidates without resolving any of them. Today it calls `mergedAudioSearch(page, name)` directly from the route. After the change it goes through `resolver.searchAudio(name)`.

**Why:** The candidate-list endpoint and the cascade share the same merged Tier 1 + Tier 3 search step (the same scoring, the same dedup, the same deterministic-clear short-circuit). Putting both behind the Resolver means one definition of "find programmes for query." Future scoring or short-circuit changes happen in one place.

**Alternatives considered:** Leaving `mergedAudioSearch` as its own deep module called directly by routes. Equivalent on testability but splits "find programmes" across two seams.

### D3: Pure DI via `createResolver({ deps })`

```ts
interface ResolverDeps {
  getPage: () => Promise<Page>
  resolveStationId: (name: string) => string | null
  getVpnReadiness: () => Promise<VpnReadiness>
  getCookieHeader: (url?: string) => Promise<string>
  log: { info: (fields: object, msg: string) => void }
}

export function createResolver(deps: ResolverDeps): Resolver { /* ... */ }
```

`index.ts` constructs the Resolver once at startup and injects it into both route registrations:

```ts
const resolver = createResolver({
  getPage,
  resolveStationId,
  getVpnReadiness,
  getCookieHeader,
  log: app.log,
})
registerPlayRoute(app, { resolver, playback })
registerResolveRoute(app, { resolver })
```

**Why:** Tests construct a Resolver with stubs:

```ts
const r = createResolver({
  getPage: async () => fakePage,
  resolveStationId: () => 'bbc_radio_fourfm',
  getVpnReadiness: async () => ({ connected: true, detected_country: 'GB' }),
  getCookieHeader: async () => 'session=abc',
  log: silentLog,
})
expect(await r.resolveContent({ kind: 'live_radio', name: 'Radio 4' })).toMatchObject({ tier: 'tier2', ... })
```

No module-level mocking, no Playwright in unit tests, no race-prone `vi.mock()` hoisting.

**Alternatives considered:**

- *Module-level functions with global lookups* — current style. Less plumbing, but tests have to globally stub `browser.ts`, `vpn.ts`, `cookieJar.ts`. Rejected because the whole point of the refactor is to make the cascade unit-testable.
- *Hybrid (DI for `page`/`cookieJar`, globals for catalog/vpn)* — splits the contract: some deps are explicit, others aren't. Reader has to know which is which. Rejected for consistency.

**Trade-off:** `index.ts` gains a small wiring block. Acceptable — wiring belongs at the entry point.

### D4: Resolver owns span emission

Every cascade entry produces three spans: `resolver.tier1`, `resolver.tier2`, `resolver.tier3`. Each carries `outcome: 'win' | 'miss' | 'skip'`. Skipped spans carry `skip_reason` (e.g. `'live_radio'`, `'tier1_path'`, `'vpn_unavailable'`, `'tier3_browser_failed'`). The Resolver emits these via the existing `withSpan` helper.

**Why:** Today `playRoute` emits them; `resolveRoute` does not. That is a tracing gap — `/resolve` and `/resolve/chosen` are invisible in observability. Centralising means one test surface for span behaviour (assert on a captured span ledger) and one place for future tracing-vendor changes.

**Behavioural change vs today:** `/resolve`, `/resolve/chosen`, `/resolve/candidates` will start emitting `resolver.tier*` spans. Span consumers (the orchestrator's `latency-observability` capability) already handle them from `/play`, so this is additive, not breaking.

### D5: Browser-playback deletion is in-scope and atomic

The dead browser-playback path comes out in the same change, not a follow-up. The mechanical scope is small (one file + ~30 lines across two others) and the natural ordering — delete dead code → refactor live code — gives a smaller diff for the actual cascade work.

**Files touched:**
- `resolver/src/browserPlayback.ts` — deleted
- `resolver/src/playback.ts:1513-1522` — re-export block deleted
- `resolver/src/index.ts:13, 223` — `PlaybackControlNotFoundError` import and handler deleted
- Any tests that exercise in-browser `<audio>`-element control — deleted (TBD which; verified via task list)
- The `/playback/state` browser fallback in `index.ts:257-262` (if any) — deleted

**Verified before deletion:** `grep` for any caller of `browserPlaybackPlay`/`browserPlaybackPause`/`browserPlaybackStop`/`browserPlaybackState`/`PlaybackControlNotFoundError` confirms no live consumer outside the resolver itself. (Confirmed during grilling — only `index.ts:13` and `index.ts:223` reference the error class; no caller imports the play/pause/stop wrappers.)

### D6: Existing `Resolved` and `Candidate` types are reused

The `Resolved` shape in `resolver/src/types.ts` (`{ tier, title, stream_url, programme_id?, vpid?, expires_at? }`) already covers every cascade outcome. The Resolver returns this type. No new type for the playback path — `playRoute` constructs its `ContentRef` from `Resolved` at the call site (one trivial mapping):

```ts
const resolved = await resolver.resolveContent({ kind, name })
await startPlayback({
  url: resolved.stream_url,
  title: resolved.title,
  source: resolved.tier,
  tier: resolved.tier,
  cookieRequired: false,
  stationId: kind === 'live_radio' ? resolveStationId(name) ?? undefined : undefined,
})
```

**Why:** Avoids introducing a third "playback-ref" type while the existing `ContentRef` and `Resolved` already coexist. The mapping is short enough to inline at the call site.

### D7: Module layout

```
resolver/src/resolver/
  index.ts          — createResolver, ContentQuery, Resolver interface (~80 lines)
  cascade.ts        — the T1→T2→T3 orchestration with span emission (~150 lines)
  candidatePick.ts  — pickBestCandidate, scoreTitle (lifted from resolveRoute) (~40 lines)
  searchAudio.ts    — thin wrapper around mergedAudioSearch (~30 lines)
```

The existing `tiers/tier1Rss.ts` and `tiers/tier2MediaSelector.ts` stay where they are — they are already adapters for one concept each, called by the cascade. The existing `resolver.ts` (which exports `resolveOnDemand(page, candidate)` for VPID extraction) becomes a private helper of the new cascade module and is renamed `resolver/vpidExtraction.ts` to avoid name collision with the new `resolver/` directory.

**Note on naming collision:** the existing `resolver/src/resolver.ts` file moves into the new directory as `vpidExtraction.ts`. The directory and the file would otherwise both be called `resolver`.

## Risks / Trade-offs

- **Risk: behavioural divergence during lift-and-shift.** Two cascades being merged into one risks subtly different fallback ordering or error mapping.
  - **Mitigation:** the lift is mechanical — copy the more complete `playRoute` cascade (which already emits spans and uses the correct `getCookieHeader('https://www.bbc.co.uk')` host hint) as the canonical version, then verify both `/play` and `/resolve` integration tests pass unchanged.
- **Risk: span emission on `/resolve*` endpoints surfaces existing tracing-consumer assumptions.**
  - **Mitigation:** confirm the orchestrator's `latency-observability` consumer treats `resolver.tier*` spans uniformly regardless of which resolver endpoint emitted them. Spot-check the trace dashboard for `/resolve/candidates` after deploy.
- **Risk: pure DI requires `getCookieHeader`'s overload signature to be consistent.** Today `playRoute` calls it with a URL hint, `resolveRoute` without.
  - **Mitigation:** the Resolver always passes the URL hint (the more correct form). `cookieJar.getCookieHeader` already accepts the optional argument; no change there.
- **Trade-off: `index.ts` wiring grows.** ~10 new lines constructing the Resolver and threading it into route registrations.
  - **Acceptable:** wiring belongs at the entry point. Reading `index.ts` becomes the canonical way to see the dependency graph.
- **Trade-off: one file rename (`resolver.ts` → `resolver/vpidExtraction.ts`) breaks any external import.**
  - **Mitigation:** grep confirms only `playRoute.ts` and `resolveRoute.ts` import from `./resolver.js`, both of which are being rewritten anyway. Container Containerfile, deployment scripts, and tests reference the resolver service by HTTP endpoint, not by file path — no deploy change.

## Migration Plan

This is a single-service refactor with no public-API change. Roll forward in one PR:

1. Add the new `resolver/src/resolver/` module with the Resolver interface and its tests.
2. Wire it into `index.ts`.
3. Switch `playRoute.ts` and `resolveRoute.ts` to use it; delete the inline cascade helpers.
4. Delete `browserPlayback.ts`, the re-exports, the `PlaybackControlNotFoundError` handler.
5. Rename `resolver.ts` → `resolver/vpidExtraction.ts`; update the cascade's import.
6. Run `make test-local` (resolver unit + integration tests).
7. Deploy to UTM via `make deploy-utm`; smoke-test `/play live_radio Radio 4`, `/resolve audio "desert island discs"`, `/resolve/candidates`, `/resolve/chosen` (cookied tier-3 path).
8. Once UTM is green for a deploy cycle, promote to Pi via `make deploy-pi`.

**Rollback:** revert the PR — the resolver is a single container, redeploy via Quadlet picks up the prior image.

## Open Questions

- None blocking. The grilling round resolved interface shape, search-endpoint ownership, dependency injection style, and span ownership. Outstanding mechanical questions (which test files exercise browser-element control, exact location of any `/playback/state` browser fallback) are answered during the task-list walkthrough, not at design time.
