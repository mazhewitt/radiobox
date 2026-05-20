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
- **BREAKING (internal): delete the legacy browser-playback HTTP surface entirely.** This includes `resolver/src/browserPlayback.ts`, the legacy re-exports at `playback.ts:1513-1522`, the six-symbol browser-playback import block in `resolver/src/index.ts:8-15`, the `playbackErrorResponse` helper at `index.ts:221-225`, the four `/playback/play|pause|stop|state` route handlers at `index.ts:227-262`, and the `getPlaybackState(page)` call inside the `/status` endpoint (replaced with the mpv `getState()`). Test files (resolver unit + integration) and the orchestrator's contract tests lose their `/playback/*` assertions. The canonical playback surface (`/play`, `/pause`, `/unpause`, `/stop`, `/state`, `/volume/*`, `/seek` — all mpv-backed) is unchanged; the deleted `/playback/*` URLs have no production caller (the orchestrator queries `GET /state`, not `/playback/state`).
- No behavioural change to `/resolve`, `/resolve/candidates`, `/resolve/chosen`, `/play`, `/playback/*` response shapes. The merged Tier 1 + Tier 3 search semantics from `content-resolution/spec.md` (including the deterministic-clear short-circuit) are preserved exactly.
- **Intentional drop:** the lifted cascade follows `playRoute`'s live-radio path (T2 only, no T3 fallback) — not `resolveRoute`'s (which navigates the browser to `https://www.bbc.co.uk/sounds/play/live/<stationId>` and re-runs MediaSelector when T2 fails). The `resolveRoute` T3 live-radio fallback is dead in practice on production: with the NordVPN dedicated IP (AS212238 CDNEXT, per memory `project_nordvpn_bbc_block`) and the anonymous `mediaset/pc/cvid` MediaSelector path (per memory `project_bbc_mediaselector_pc_cvid`), T2 should not fail for live radio, and there is no test in the current suite exercising the T3 live-radio fallback. After this change, `/resolve { kind: 'live_radio' }` returns `tier_exhausted` if T2 fails, matching `/play`'s existing behaviour.

## Capabilities

### New Capabilities

(none)

### Modified Capabilities

- `content-resolution`: Adds a requirement that `resolver.tier1/2/3` span emission is uniform across every cascade entry (live, audio-search, audio-candidate). Today this requirement is implicit and the implementation has drifted; the change makes it explicit.

## Impact

- **Sub-system:** `resolver/` (Node/TypeScript) only. No Rust orchestrator change, no satellite change.
- **Deployment targets:** Pi (prod) and UTM (dev) via the existing Quadlet resolver container — no packaging change, no Containerfile change.
- **Content tiers:** All three (T1 RSS, T2 MediaSelector, T3 browser-assisted VPID extraction). No tier semantics change — only where the cascade logic lives.
- **Code deleted:** `resolver/src/browserPlayback.ts` (222 lines), the cascade duplication in `playRoute.ts` (~140 lines, ~325-464) and `resolveRoute.ts` (~110 lines, ~99-207), the dead re-exports in `playback.ts` (~10 lines), the `/playback/*` HTTP endpoints and the `playbackErrorResponse` helper in `index.ts:221-262` (~45 lines), browser-playback tests in `resolver/tests/unit/routes.test.ts` (~80 lines) and `resolver/tests/integration/bbc-sounds.integration.test.ts` (~40 lines), and `/playback/*` assertions in three orchestrator contract test files.
- **Code added:** `resolver/src/resolver/` module (estimated ~300-400 lines including the cascade, the search wrapper, and the tagged-union dispatcher).
- **Tests:** `resolver.test.ts` becomes the cascade's primary test surface (today it only tests `resolveOnDemand(page, candidate)`, the VPID-extraction helper). `playRoute.test.ts` and `resolveRoute.test.ts` shrink to "route maps body to query, calls resolver, formats response." Browser-playback tests (if any) are deleted with the file.
- **Risk:** Low. No external HTTP contract changes; the cascade behaviour is preserved by construction (the new module is built by lifting the existing logic into one place). The main risk is the span-emission normalisation surfacing existing tracing-consumer assumptions — verified via integration tests before merge.
