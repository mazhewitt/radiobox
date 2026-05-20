## 1. Verify scope (vm)

- [ ] 1.1 Grep for all live callers of `browserPlaybackPlay`, `browserPlaybackPause`, `browserPlaybackStop`, `browserPlaybackState`, `PlaybackControlNotFoundError`, `NoMediaElementError` across the whole repo (Rust crates, satellite, tests, scripts). Record the result in this task list — should be empty outside `resolver/src/browserPlayback.ts`, `resolver/src/playback.ts` (re-export block), and `resolver/src/index.ts:13/223`.
- [ ] 1.2 Grep for any `/playback/state` handler that falls back to browser state if mpv state is missing. Note the file/line for deletion in step 5.
- [ ] 1.3 Identify any test files that exercise in-browser `<audio>`-element control via `browserPlayback*` exports (likely none in `resolver/tests/`, but verify). List them in this task for deletion in step 5.
- [ ] 1.4 Confirm `cookieJar.getCookieHeader(url?: string)` accepts an optional URL hint and that passing `'https://www.bbc.co.uk'` is the correct canonical form (the form `playRoute` uses today).

## 2. New Resolver module — types and skeleton (vm)

- [ ] 2.1 Create `resolver/src/resolver/` directory.
- [ ] 2.2 Create `resolver/src/resolver/index.ts` exporting the `Resolver` interface, `ContentQuery` tagged union, and `ResolverDeps` interface (see design.md D1, D3 for exact shapes). Stub `createResolver(deps)` returning `resolveContent` and `searchAudio` that both throw `Error('not implemented')`.
- [ ] 2.3 Add `MergedSearchResult` re-export from `mergedSearch.ts` if not already exported in a usable shape, so route handlers can consume `searchAudio`'s return type without importing `mergedSearch.ts` directly.
- [ ] 2.4 Compile (`npm run build` in `resolver/`) — the file should typecheck with stubs.

## 3. Resolver cascade module — lift the existing logic (vm)

- [ ] 3.1 Create `resolver/src/resolver/candidatePick.ts` exporting `pickBestCandidate(query, candidates)` and `scoreTitle(query, title)`. Lift the implementations from `resolveRoute.ts:30-63` byte-for-byte (this is the canonical copy — `playRoute.ts`'s copy is identical but redundant).
- [ ] 3.2 Create `resolver/src/resolver/cascade.ts` containing private helpers `resolveLiveRadio(deps, name, tried)`, `resolveAudioBySearch(deps, name, tried)`, and `resolveAudioByCandidate(deps, candidate, tried)`. Lift the cascade body from `playRoute.ts:325-464` (the more complete copy with span emission and the `'https://www.bbc.co.uk'` cookie-header host hint) — adapt to receive `deps` instead of looking up globals, and to return `Resolved` (not `ContentRef`).
- [ ] 3.3 Wire `cascade.ts` into `index.ts`'s `createResolver`: `resolveContent(query)` dispatches on `query.kind` to one of the three private helpers and returns `Resolved`.
- [ ] 3.4 Create `resolver/src/resolver/searchAudio.ts` wrapping `mergedAudioSearch(page, name)`. The wrapper logs the same structured-log line `'merged audio search'` that today appears in `resolveRoute.ts:147` and `resolveRoute.ts:233` (one place, two log sites collapse into one).
- [ ] 3.5 Wire `searchAudio` into `createResolver`.
- [ ] 3.6 Rename `resolver/src/resolver.ts` (the VPID-extraction file) to `resolver/src/resolver/vpidExtraction.ts`. Update the cascade's import accordingly. (The directory and the renamed file otherwise collide.)

## 4. Resolver unit tests (vm)

- [ ] 4.1 Create `resolver/tests/unit/resolverModule.test.ts`. Build a Resolver with fully-stubbed deps (silent log, fake `getPage`, fake `resolveStationId`, VPN always-GB, fake cookie header). Verify the cascade produces the right `Resolved` shape and the right span sequence for each of: live-radio (T2 wins), live-radio (T2 fails → T3 wins), audio-search (T1 short-circuit), audio-search (T1 + T3 merge), audio-candidate (tier1 RSS), audio-candidate (tier3 → tier2).
- [ ] 4.2 Add a span-capture helper that intercepts `withSpan` calls during the test so assertions can be made on `(name, attrs)` tuples.
- [ ] 4.3 Verify the `tier_exhausted` error path: when every tier fails, the resolver throws `ResolverError(kind: 'tier_exhausted')` with a `tried` array containing every attempted tier.
- [ ] 4.4 Verify the existing `resolver.test.ts` (VPID extraction tests) still pass after the file rename in 3.6 — they only need an updated import path.

## 5. Delete dead browser-playback code (vm)

- [ ] 5.1 Delete `resolver/src/browserPlayback.ts`.
- [ ] 5.2 Delete the re-export block in `resolver/src/playback.ts:1513-1522`.
- [ ] 5.3 Delete the `PlaybackControlNotFoundError` import at `resolver/src/index.ts:13` and the handler at `resolver/src/index.ts:223`.
- [ ] 5.4 Delete the `/playback/state` browser-state fallback if any was identified in task 1.2.
- [ ] 5.5 Delete the test files identified in task 1.3.
- [ ] 5.6 `npm run build` — must pass.
- [ ] 5.7 `npm test` in `resolver/` — must pass (excluding any tests that depended on browser-playback paths, which were deleted in 5.5).

## 6. Wire Resolver into routes (vm)

- [ ] 6.1 In `resolver/src/index.ts`, construct the Resolver after `setCatalogCache` and before route registration: `const resolver = createResolver({ getPage, resolveStationId, getVpnReadiness, getCookieHeader, log: app.log })`.
- [ ] 6.2 Update `registerPlayRoute(app)` signature to `registerPlayRoute(app, { resolver })`. Inside, replace the cascade helpers (`resolveToContentRef`, `resolveLiveRadio`, `resolveOnDemand`, `resolveChosenToContentRef`, `pickBestCandidate`) with calls to `resolver.resolveContent(query)`. The result-to-`ContentRef` mapping happens inline at the call site (see design.md D6).
- [ ] 6.3 Update `registerResolveRoute(app)` signature to `registerResolveRoute(app, { resolver })`. Replace `resolveOnDemandSingleCall`, `resolveLiveRadio`, `resolveChosenCandidate`, `pickBestCandidate`, `scoreTitle` with calls to `resolver.resolveContent(query)`. Replace direct `mergedAudioSearch(page, name)` calls in `/resolve/candidates` with `resolver.searchAudio(name)`.
- [ ] 6.4 Delete the now-unused helpers from `playRoute.ts` and `resolveRoute.ts`. The two route files should drop ~140 and ~110 lines respectively.
- [ ] 6.5 `npm run build` — must pass.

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
