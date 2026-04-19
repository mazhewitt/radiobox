## 1. Playback module scaffolding (vm)

- [x] 1.1 Create `vm-service/src/playback.ts` exporting a `PlaybackState` TypeScript type matching the canonical shape (`state`, optional `mediaTime`, `duration`, `source`, `error`) and the enum of six state values
- [x] 1.2 Add an internal constant `ACCEPTED_PLAY_NAMES` / `ACCEPTED_PAUSE_NAMES` (strings + regex fallbacks) in the same module, kept as the single source of truth for accessible-name matching
- [x] 1.3 Export a pure function `mapMediaFieldsToState(fields)` that takes `{ readyState, paused, currentTime, error }` and returns a canonical `PlaybackState` — no Playwright imports — so it can be unit-tested without a browser

## 2. Shadow-DOM state probe (vm)

- [x] 2.1 Implement `probeMediaElement(page)` in `playback.ts`: one `page.evaluate` that walks shadow roots to find the first `<audio>`/`<video>`, returns `{ readyState, paused, currentTime, duration, error, currentSrc }` or `null` if absent
- [x] 2.2 Implement `getPlaybackState(page)` composing `probeMediaElement` + `mapMediaFieldsToState`, returning `idle` when the probe returns null
- [x] 2.3 Unit-test `mapMediaFieldsToState` against fixtures for every state (`playing`, `paused`, `stopped`, `loading`, `error`, `idle`) in `vm-service/tests/unit/playback.test.ts`

## 3. Verb implementations (vm)

- [x] 3.1 Implement `playbackPlay(page)`: resolve control via `ACCEPTED_PLAY_NAMES` → click → poll `getPlaybackState` every 100ms up to 2000ms until `state` is `playing` or `loading` → return final state
- [x] 3.2 Implement `playbackPause(page)`: same pattern with `ACCEPTED_PAUSE_NAMES` → return state (expecting `paused`)
- [x] 3.3 Implement `playbackStop(page)`: pause (reusing `playbackPause`), then if `duration` is finite, `page.evaluate` seek the media element `currentTime = 0` inside the same shadow-DOM walk; return final state
- [x] 3.4 Each verb throws a typed `PlaybackControlNotFoundError` when no matching control exists and `NoMediaOnPageError` when no media element is present, so the route layer can map to HTTP 404 vs 409

## 4. Fastify routes (vm)

- [x] 4.1 Add `POST /playback/play`, `/playback/pause`, `/playback/stop` routes in `vm-service/src/index.ts` that delegate to the three verb functions, translating typed errors to 404 / 409 per spec
- [x] 4.2 Add `GET /playback/state` route returning `getPlaybackState(page)` directly
- [x] 4.3 Extend `GET /status` to include `playback: await getPlaybackState(page).catch(() => ({ state: "idle" }))`, leaving all other fields untouched

## 5. Unit test migration (vm)

- [x] 5.1 In `vm-service/tests/unit/routes.test.ts`, add `describe('/playback/play' | '/playback/pause' | '/playback/stop')` blocks that mock the `playback.ts` verb functions and assert 200 / 404 / 409 translation based on the typed errors thrown
- [x] 5.2 Add `describe('/playback/state')` covering the six canonical state values produced by `mapMediaFieldsToState` for mocked media-field inputs
- [x] 5.3 Update the existing `describe('/status')` block in `routes.test.ts` to assert the response includes `playback` and to cover the case where `getPlaybackState` rejects (expects `state: "idle"` fallback)
- [x] 5.4 Leave the existing `describe('/action')` block intact — `/action` is still supported for non-playback clicks

## 6. Integration test migration (vm)

- [x] 6.1 In `vm-service/tests/integration/bbc-sounds.integration.test.ts`, delete the `describe('POST /action')` block that clicks `{role: 'button', name: '/Play/i'}`; replace with a `describe('POST /playback/*')` block that navigates to the same live BBC Sounds URL, calls `/playback/play`, and asserts the response state is `playing` or `loading`
- [x] 6.2 Extend the new block to call `/playback/pause` → assert `paused`; then `/playback/stop` → assert `stopped`. Document in a header comment that UK VPN on the VM is required (matches the existing integration-suite convention)
- [x] 6.3 Add an integration test that POSTs `/playback/play` on a blank page (post-navigate `about:blank`) and asserts HTTP 409 with the expected error message
- [x] 6.4 Extend the existing `/status` integration assertion to require a `playback` field whose `state` is one of the six canonical values

## 7. Docs & deployment (vm)

- [x] 7.1 Update `vm-service/README.md` (or create one if absent) with the new endpoints and the canonical state shape; remove any prior reference to calling `/action` for playback
- [x] 7.2 Run `npm --prefix vm-service run build` and `npm --prefix vm-service run test:unit` locally; confirm green
- [x] 7.3 Deploy via `deploy/vm/deploy.sh`, then manually verify against the running VM: `curl -X POST http://<vm>:3000/playback/play` on a live BBC page returns a `playing`/`loading` state and `GET /status` includes `playback`
