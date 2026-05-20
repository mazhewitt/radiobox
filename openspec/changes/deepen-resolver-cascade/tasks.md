## 1. Verify scope (vm)

- [x] 1.1 Grep for all live callers of `browserPlaybackPlay/Pause/Stop/State`, `PlaybackControlNotFoundError`, `NoMediaOnPageError`. **Findings:**
  - `resolver/src/browserPlayback.ts` — defines them (deletion target)
  - `resolver/src/playback.ts:1513-1522` — re-export block (deletion target)
  - `resolver/src/index.ts:8-15` — imports **all six** symbols (`getPlaybackState`, `playbackPlay`, `playbackPause`, `playbackStop`, `PlaybackControlNotFoundError`, `NoMediaOnPageError`), not just the one named in task 5.3
  - `resolver/src/index.ts:221-262` — `playbackErrorResponse` helper + `/playback/play|pause|stop|state` route handlers
  - `resolver/src/index.ts:282` — `/status` endpoint calls `getPlaybackState(page)`
  - `resolver/tests/unit/routes.test.ts` — mocks and 5 describe blocks for `/playback/*`
  - `resolver/tests/integration/bbc-sounds.integration.test.ts:109-148` — 4 integration tests for `/playback/play|pause|state`
  - `crates/radiobox-orchestrator/tests/level4_http_e2e.rs:210-229` — references `/playback/state|pause|play|stop`
  - `crates/radiobox-orchestrator/tests/level3_cli.rs:61,205-206` — error-message string match on `/playback/play`
  - `crates/radiobox-orchestrator/tests/mcp_contract_common/mod.rs:144-163` — references `/playback/state|pause|play|stop`
  - **No production caller in `crates/radiobox-orchestrator/src/**`** — orchestrator's playback-state path hits `GET /state` (mpv-backed), not `/playback/state`. The browser-backed surface is dead in production.
- [x] 1.2 `/playback/state` handler at `resolver/src/index.ts:254-262` calls browser-backed `getPlaybackState(page)`. No mpv fallback — it is *only* browser-backed. Deletion target.
- [x] 1.3 Test files exercising the browser-playback HTTP surface:
  - `resolver/tests/unit/routes.test.ts` — 5 describe blocks for `/playback/play|pause|stop|state` (~80 lines)
  - `resolver/tests/integration/bbc-sounds.integration.test.ts:109-148` — 4 `/playback/*` it-blocks (~40 lines)
  - Listed for deletion in step 5.
- [x] 1.4 Confirmed: `cookieJar.getCookieHeader(targetUrl?: string)` at `resolver/src/cookieJar.ts:47` accepts an optional URL. Passing `'https://www.bbc.co.uk'` is the canonical form used by `playRoute.ts` today.

## 2. New Resolver module — types and skeleton (vm)

- [x] 2.1 Create `resolver/src/resolver/` directory.
- [x] 2.2 Create `resolver/src/resolver/index.ts` exporting the `Resolver` interface, `ContentQuery` tagged union, and `ResolverDeps` interface (see design.md D1, D3 for exact shapes). Stub `createResolver(deps)` returning `resolveContent` and `searchAudio` that both throw `Error('not implemented')`.
- [x] 2.3 Re-export `MergedResult` from `mergedSearch.ts` (the actual export name; design.md called it `MergedSearchResult` but the code uses `MergedResult`). Route handlers can now type `searchAudio`'s return without importing `mergedSearch.ts` directly.
- [x] 2.4 `npm run build` — passes.

## 3. Resolver cascade module — lift the existing logic (vm)

- [x] 3.1 Lifted `pickBestCandidate` and `scoreTitle` into `resolver/src/resolver/candidatePick.ts`.
- [x] 3.2 Lifted the cascade body from `playRoute.ts:325-464` into `resolver/src/resolver/cascade.ts` as three private helpers (`resolveLiveRadio`, `resolveAudioBySearch`, `resolveAudioByCandidate`). Each takes `deps`, returns `Resolved`, and preserves the playRoute span emission + `'https://www.bbc.co.uk'` cookie-header host hint.
- [x] 3.3 Wired `cascade.ts` into `index.ts`'s `createResolver`: `resolveContent(query)` dispatches on `query.kind`.
- [x] 3.4 Created `resolver/src/resolver/searchAudio.ts` wrapping `mergedAudioSearch(page, name)` with the structured `'merged audio search'` log line.
- [x] 3.5 Wired `searchAudio` into `createResolver`.
- [x] 3.6 `git mv`'d `resolver/src/resolver.ts` → `resolver/src/resolver/vpidExtraction.ts`. Fixed its internal relative imports (`./auth.js` → `../auth.js`, `./navigation.js` → `../navigation.js`) and updated all 12 import sites across `src/` and `tests/`. `npm run build` passes.

## 4. Resolver unit tests (vm)

- [x] 4.1 Created `resolver/tests/unit/resolverModule.test.ts` with 15 cases covering every cascade entry: live-radio T2-wins / T2-fails / VPN-not-GB / unknown-station, audio-search T1 short-circuit / unknown, audio-candidate tier1 / tier1-fails / tier3→tier2-win / tier3-fails / tier3+tier2-fails / browser-unavailable, and three `Resolver.searchAudio` cases covering the spec scenario 2 outcomes (short-circuit, merge, neither).
- [x] 4.2 Span-capture helper `captureSpans` / `captureSpansAndError` runs the resolver inside `runWithTurnId` with a log sink that filters `radiobox.span/v1` entries — assertions match on `(stage, attrs)` tuples.
- [x] 4.3 `tier_exhausted` paths verified across all four cascade-exhaustion branches; `tried` array contents asserted for each (including the tier-label fix from the critic review: tier2 failures now correctly push `tier: 'tier2'`, not `tier: 'tier3'`).
- [x] 4.4 The existing VPID-extraction tests (now at `resolver/tests/unit/resolver.test.ts` with updated import path) pass — 17 tests green, no behaviour change.

## 5. Delete dead browser-playback code (vm + crates)

Scope expanded after task 1 discovery: the `/playback/play|pause|stop|state` HTTP endpoints in `index.ts` actively call browser-backed implementations, and the `/status` endpoint pulls browser-backed playback state into its response. None of these have a production caller (orchestrator hits `GET /state`, the mpv-backed surface). Full delete:

- [x] 5.1 Deleted `resolver/src/browserPlayback.ts` (222 lines, `git rm`).
- [x] 5.2 Deleted the re-export block in `resolver/src/playback.ts`.
- [x] 5.3 Deleted from `resolver/src/index.ts`: the six-symbol import block, the `playbackErrorResponse` helper, the four `/playback/play|pause|stop|state` route handlers (~50 lines total).
- [x] 5.4 `/status` rewired to use mpv `getState()` (no `page` arg). Response shape preserved with the canonical `state` value.
- [x] 5.5 Deleted browser-playback tests:
  - `resolver/tests/unit/routes.test.ts`: the four `/playback/*` describe blocks (~80 lines) and the obsolete `/status` "playback-probe errors as state=error" + "getPlaybackState" tests (replaced with one mpv-getState assertion).
  - `resolver/tests/integration/bbc-sounds.integration.test.ts`: the `POST /playback/*` describeLive block (~45 lines).
- [x] 5.6 Cross-crate orchestrator cleanup:
  - `level4_http_e2e.rs`: removed the four `/playback/*` stub routes from the resolver mock.
  - `mcp_contract_common/mod.rs`: removed the same four stub routes.
  - `level3_cli.rs`: deleted the `cli_play_radio_reports_playback_state_on_contract_failure` test (28 lines) and collapsed the now-unreachable `else if resolver_reachable` mock branch returning the `/playback/play failed` envelope.
- [x] 5.7 `npm run build` in `resolver/` — passes.
- [x] 5.8 `npm test` in `resolver/` — 238 tests pass (was 252; the 14-test drop matches the deleted browser-playback describe blocks).
- [x] 5.9 `cargo test -p radiobox-orchestrator` — all tests pass; no failures, no regressions.

## 6. Wire Resolver into routes (vm)

- [x] 6.1 Constructed the Resolver in `resolver/src/index.ts` after `setCatalogCache` and before route registration, with `getPage`, `getBrowserStatus`, `resolveStationId`, `getVpnReadiness`, `getCookieHeader`, and a Fastify-wrapped log. (Added the new imports for `getBrowserStatus`, `resolveStationId`, `getVpnReadiness`, `getCookieHeader`, `createResolver`.)
- [x] 6.2 `registerPlayRoute(app, { resolver })`: both `/play` and `/play/chosen` now call `resolver.resolveContent({ kind: 'live_radio' | 'audio_search' | 'audio_candidate', ... })` and convert `Resolved` → `ContentRef` via two small inline helpers (`resolvedToContentRef`, `candidateResolvedToContentRef`). `mapPlaybackError` simplified — it now reads `tried` off the `ResolverError` instead of a route-side accumulator. The `/state/:station_pid/:date` schedule endpoint keeps its own inline `ensureVpnReady` (the schedule path is unrelated to the cascade).
- [x] 6.3 `registerResolveRoute(app, { resolver })`: `/resolve`, `/resolve/chosen`, `/resolve/candidates` are now thin handlers. `/resolve/candidates` calls `resolver.searchAudio(body.name)`; `/resolve/chosen` calls `resolver.resolveContent({ kind: 'audio_candidate', candidate })`; `/resolve` dispatches on `kind` and calls `resolveContent`. The route file dropped from 344 lines to 137.
- [x] 6.4 Old cascade helpers deleted: `playRoute.ts` lost `resolveToContentRef`, `resolveLiveRadio`, `resolveOnDemand`, `resolveChosenToContentRef`, `pickBestCandidate` (~145 lines). `resolveRoute.ts` lost `resolveLiveRadio`, `resolveOnDemandSingleCall`, `resolveChosenCandidate`, `pickBestCandidate`, `scoreTitle`, `ensureVpnReady`, `ensureBrowserReady` (~140 lines plus surrounding helpers). `mergedSearch.ts` import of `scoreTitle` redirected from `./resolveRoute.js` to `./resolver/candidatePick.js`.
- [x] 6.5 `npm run build` in `resolver/` — passes.

## 7. Route-level tests (vm)

- [ ] 7.1 Update `resolver/tests/unit/playRoute.test.ts` to construct the route with a stub Resolver. Verify the route maps `POST /play` body to the correct `ContentQuery`, calls `resolver.resolveContent`, and formats the response.
- [ ] 7.2 Update `resolver/tests/unit/routes.test.ts` (and any other route-level tests) similarly for `POST /resolve`, `POST /resolve/chosen`, `POST /resolve/candidates`.
- [ ] 7.3 Verify cascade-behaviour tests inside the old route tests are now either deleted (covered by `resolverModule.test.ts`) or moved into `resolverModule.test.ts`. No test should be testing the cascade through HTTP if it can be tested directly against the Resolver.
- [ ] 7.4 Full `npm test` in `resolver/` — must pass.

## 8. Integration verification (vm)

- [ ] 8.1 Run `resolver/tests/integration/resolver.integration.test.ts` — must pass (this is the end-to-end harness against a real BBC + browser).
- [ ] 8.2 Run `resolver/tests/integration/podcast.integration.test.ts` — covers Tier 1 RSS path.
- [ ] 8.3 Run `resolver/tests/integration/live-radio-uk-stream.integration.test.ts` — covers Tier 2 live path.
- [ ] 8.4 Run `resolver/tests/integration/bbc-sounds.integration.test.ts` — covers Tier 3 → Tier 2 on-demand path. (Per memory `feedback_lima_skip_bbc_browser`: this MUST be run on UTM, not Lima — `RADIOBOX_SKIP_BBC_BROWSER_TESTS=1` skips on Lima.)

## 9. Deploy and smoke (vm)

- [ ] 9.1 `make deploy-utm` — ship the changed resolver container to the laptop-local UTM VM.
- [ ] 9.2 Smoke-test against the UTM resolver: `POST /play { kind: "live_radio", name: "Radio 4" }`, `POST /resolve { kind: "audio", name: "desert island discs" }`, `POST /resolve/candidates { name: "the news quiz" }`, `POST /resolve/chosen { ... }` with a known tier-1 and a known tier-3 candidate. All should return the same byte shapes as today.
- [ ] 9.3 Inspect traces for the `/resolve*` endpoints — confirm `resolver.tier1/2/3` spans are now present with correct outcomes (this is the spec change in `content-resolution`).
- [ ] 9.4 After a green UTM cycle, `make deploy-pi` — promote to the kitchen Pi.
- [ ] 9.5 End-to-end smoke from the wake-word flow: "Hey Jarvis, play Radio 4" / "Hey Jarvis, play Desert Island Discs" / "Hey Jarvis, play the news quiz podcast" — each should produce audio.

## 10. Tidy-up

- [ ] 10.1 Run `openspec validate deepen-resolver-cascade` — must report valid.
- [ ] 10.2 Commit the change in coherent slices (one commit per task group is ideal: scope-verify, new module + tests, dead-code deletion, route wiring, integration). Keep `5. Delete dead browser-playback code` as its own commit for easy revert.
- [ ] 10.3 Once merged and verified in production for one deploy cycle, run `/opsx:archive deepen-resolver-cascade`.
