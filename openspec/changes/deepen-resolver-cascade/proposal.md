## Why

The `resolver/` service has two near-identical implementations of the T1→T2→T3 cascade — one inside `playRoute.ts` and one inside `resolveRoute.ts`. They have already drifted: `playRoute` emits `resolver.tier1/2/3` spans inline (including `skip_reason` for skipped tiers); `resolveRoute` emits none. `playRoute` passes a host hint to `getCookieHeader`; `resolveRoute` does not. The cascade is also untestable except end-to-end through HTTP, because there is no module to mock.

In parallel, `browserPlayback.ts` (in-browser `<audio>`-element control) is dead code: the canonical playback path has been mpv since slice 6, but the file, its re-exports in `playback.ts`, and the `PlaybackControlNotFoundError` handler in `index.ts` are still wired in. Together these are a small, low-risk cleanup that pairs naturally with the cascade refactor.

This change is a Phase 3 structural deepening of the **resolver** service: bring the code into alignment with the `content-resolution` spec's existing vocabulary (which already describes "the resolver" as one coherent thing) and make the cascade unit-testable.

## What Changes

- Introduce `resolver/src/resolver/index.ts` exporting `createResolver(deps)` — a deep module owning the T1→T2→T3 cascade behind a tagged-union interface: `resolveContent(query: ContentQuery): Promise<Resolved>` plus `searchAudio(name): Promise<MergedSearchResult>`.
- Dependencies injected at construction (`getPage`, `resolveStationId`, `getVpnReadiness`, `getCookieHeader`, `log`) — no module-global lookups inside the cascade.
- The Resolver owns `resolver.tier1/2/3` span emission for every cascade entry. Skipped tiers emit `outcome: 'skip'` with `skip_reason`. **This normalises the current drift** where `playRoute` emits skipped-tier spans and `resolveRoute` does not.
- `playRoute.ts` collapses: `/play` becomes `parse body → resolver.resolveContent(query) → playback.start(resolved)`. The 460-line resolution helper block (`resolveToContentRef`, `resolveLiveRadio`, `resolveOnDemand`, `resolveChosenToContentRef`, `pickBestCandidate`, `scoreTitle`) is deleted.
- `resolveRoute.ts` collapses: `/resolve`, `/resolve/chosen`, `/resolve/candidates` become thin route handlers that call `resolver.resolveContent` or `resolver.searchAudio` and format the response.
- **BREAKING (internal): delete `resolver/src/browserPlayback.ts`**, the legacy re-exports at `playback.ts:1513-1522`, the `PlaybackControlNotFoundError` import + handler in `index.ts:223`, and any test fixtures exercising in-browser `<audio>`-element control. No external API change — the `/playback/*` endpoints remain mpv-backed exactly as today.
- No behavioural change to `/resolve`, `/resolve/candidates`, `/resolve/chosen`, `/play`, `/playback/*` response shapes. The merged Tier 1 + Tier 3 search semantics from `content-resolution/spec.md` (including the deterministic-clear short-circuit) are preserved exactly.

## Capabilities

### New Capabilities

(none)

### Modified Capabilities

- `content-resolution`: Adds a requirement that `resolver.tier1/2/3` span emission is uniform across every cascade entry (live, audio-search, audio-candidate). Today this requirement is implicit and the implementation has drifted; the change makes it explicit.

## Impact

- **Sub-system:** `resolver/` (Node/TypeScript) only. No Rust orchestrator change, no satellite change.
- **Deployment targets:** Pi (prod) and UTM (dev) via the existing Quadlet resolver container — no packaging change, no Containerfile change.
- **Content tiers:** All three (T1 RSS, T2 MediaSelector, T3 browser-assisted VPID extraction). No tier semantics change — only where the cascade logic lives.
- **Code deleted:** `resolver/src/browserPlayback.ts` (222 lines), the cascade duplication in `playRoute.ts` (~140 lines, ~325-464) and `resolveRoute.ts` (~110 lines, ~99-207), the dead re-exports in `playback.ts` (~10 lines), the `PlaybackControlNotFoundError` handler in `index.ts`.
- **Code added:** `resolver/src/resolver/` module (estimated ~300-400 lines including the cascade, the search wrapper, and the tagged-union dispatcher).
- **Tests:** `resolver.test.ts` becomes the cascade's primary test surface (today it only tests `resolveOnDemand(page, candidate)`, the VPID-extraction helper). `playRoute.test.ts` and `resolveRoute.test.ts` shrink to "route maps body to query, calls resolver, formats response." Browser-playback tests (if any) are deleted with the file.
- **Risk:** Low. No external HTTP contract changes; the cascade behaviour is preserved by construction (the new module is built by lifting the existing logic into one place). The main risk is the span-emission normalisation surfacing existing tracing-consumer assumptions — verified via integration tests before merge.
