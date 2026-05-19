## 1. Orchestrator state machine (mac-studio)

- [x] 1.1 Add `PlaybackIntent` enum + `PriorState` struct in a new module `crates/radiobox-orchestrator/src/playback_intent.rs`; expose state transitions (`enter_playing`, `enter_user_stopped`, `enter_listen_ducked`, `end_listen`)
- [x] 1.2 Add `playback_intent: RwLock<PlaybackIntent>` and `current_listen_token: RwLock<Option<u64>>` fields to `ServerState`; initialise to `Idle` / `None`
- [x] 1.3 Add `RADIOBOX_LISTEN_WATCHDOG_MS` config var (default 20000) plumbed through `Config`
- [x] 1.4 Write unit tests for state transitions covering all the scenarios in `specs/audio-duck-on-wake/spec.md` (Stop after listen, Play after stop, Cancel after duck, watchdog firing, stale token handling)

## 2. End-of-listen central path (mac-studio)

- [x] 2.1 Implement `end_listen(state)` that reads `PlaybackIntent`, calls provider-appropriate resume only on `ListenDucked`, and transitions state. Reuse `attempt_implicit_unpause` for the actual resume call but gate the entire branch in `end_listen`
- [x] 2.2 Add a once-per-window guard: `end_listen` checks/clears `current_listen_token` so duplicate calls (cancel + watchdog, cancel + listen, etc.) are no-ops on the second call
- [x] 2.3 Unit-test `end_listen` for: `ListenDucked` → resume + transition; `UserStopped` → no-op; `Idle` → no-op; `Playing` → no-op; double-call → second call is a no-op

## 3. Listening-start handler updates (mac-studio)

- [x] 3.1 Mint a fresh `listen_token: u64` on `/listening/start`, store in `current_listen_token`, return in the response body alongside existing fields
- [x] 3.2 Transition `PlaybackIntent` to `ListenDucked { prior: Playing(current_provider) }` when prior was `Playing`; leave state unchanged when prior was `Idle` / `UserStopped` (the existing pause call still fires on Spotify for the no-op-pause semantics)
- [x] 3.3 Spawn the watchdog `tokio::task` with the token + watchdog duration; on fire, check `current_listen_token == Some(token)` and call `end_listen` + log `listen_watchdog_fired` at WARN
- [x] 3.4 Integration test: `/listening/start` returns `listen_token` and state shows `ListenDucked` when something was playing

## 4. Listening-cancel endpoint (mac-studio)

- [x] 4.1 Add `POST /listening/cancel` route handler accepting optional `{ token?: u64 }` body and returning `200 {}`
- [x] 4.2 On receipt, call `end_listen` (which handles the once-per-window guard via `current_listen_token`)
- [x] 4.3 Add the route to `crates/radiobox-orchestrator/src/http.rs` router; export the handler symbol
- [x] 4.4 Integration test: `/listening/cancel` after `/listening/start` triggers resume on `ListenDucked`; second `/listening/cancel` for same token is a 200 no-op

## 5. Skill outcome refactor (mac-studio)

- [x] 5.1 Remove `should_unpause_after: bool` from `SkillOutcome` in `crates/radiobox-orchestrator/src/skills/shared.rs` (or wherever it's defined)
- [x] 5.2 Update every `SkillOutcome { ... }` literal across `crates/radiobox-orchestrator/src/skills/*.rs` to omit the field (compiler will enumerate)
- [x] 5.3 In each play-shaped skill (`now_playing` play paths, `bbc` play paths, `spotify` play path, `playback_control` Resume / Restart), call `playback_intent.enter_playing(provider)` after the resolver / Spotify call returns success
- [x] 5.4 In each stop-shaped skill (`playback_control` Stop / Pause / Spotify Stop, `stop_everything`, `spotify` pause), call `playback_intent.enter_user_stopped()` after the resolver / Spotify call returns success
- [x] 5.5 Delete the `should_unpause_after` invocation in `http.rs` `/say` and `/listen` success branches; replace with `end_listen(state).await`
- [x] 5.6 Update `finalize_listen_error` to call `end_listen(state).await` instead of `attempt_implicit_unpause`
- [x] 5.7 Update `crates/radiobox-orchestrator/src/whatsapp_inbound.rs:235` (text-input path) to call `end_listen` instead of `attempt_implicit_unpause`
- [x] 5.8 Run `cargo build -p radiobox-orchestrator` and fix every compile error from the field removal

## 6. Test updates (mac-studio)

- [x] 6.1 Update existing skill router tests that assert `should_unpause_after` — drop those assertions (they're now redundant; resume policy lives in `end_listen`)
- [x] 6.2 Add regression integration test "stop then weather does not resume" — POST `/say` with stop, then POST `/listening/start` + `/listen` with weather; assert no `spotify_client.resume()` call (use existing test doubles or HTTP-level capture)
- [x] 6.3 Add regression integration test "stop then misroute does not resume" — POST `/say` with stop, then POST `/listen` with a transcript that triggers an error; assert no resume call
- [x] 6.4 Add regression integration test "false wake then cancel resumes" — POST `/listening/start`, then POST `/listening/cancel`; assert resume call happened
- [x] 6.5 Add regression integration test "false wake watchdog fires" — POST `/listening/start`, sleep past `RADIOBOX_LISTEN_WATCHDOG_MS` (use a low override like 200 ms in the test), assert resume call happened and `listen_watchdog_fired` was logged

## 7. Satellite cancel POST (satellite — Pi/UTM)

- [x] 7.1 Add helper `post_listening_cancel(orchestrator_base_url, token)` in `satellite/src/orchestrator_client.py` (or wherever the existing `/listening/start` client lives); 500 ms timeout, fire-and-forget, returns Bool
- [x] 7.2 Capture `listen_token` from the `/listening/start` response body (when present) and stash on the wake-loop iteration
- [x] 7.3 On the `wake.no_speech_after_boop` path in `satellite/src/wakeword.py` (around line 1257 today), call `post_listening_cancel(token)` before returning to the wake-listening state; log `listening_cancel_failed` at WARN on failure
- [x] 7.4 On the first-window-bail-with-boop-suppressed path (fixture mode OR missing boop asset), call `post_listening_cancel(token)` immediately; do NOT call it on the preroll-rescue dispatch path
- [x] 7.5 Satellite unit test: stub orchestrator, simulate no-speech-after-boop, assert POST `/listening/cancel` fires with the captured token
- [x] 7.6 Satellite unit test: stub orchestrator returning 404, simulate no-speech-after-boop, assert WARN log + no crash

## 8. End-to-end validation (UTM first, then Pi)

- [x] 8.1 `make deploy-utm` and run existing wake-then-stop e2e; confirm no behaviour regression
- [x] 8.2 New UTM e2e script `deploy/satellite/tests/wake-false-wake-resume-e2e.sh`: play radio, simulate wake-word-only utterance, assert resolver state returns to `playing` within 2 s of bail
- [x] 8.3 New UTM e2e script `deploy/satellite/tests/wake-stop-then-weather-e2e.sh`: play radio, "stop", wake + "what's the weather", assert resolver state remains `idle` (not `playing`) after weather TTS finishes
- [x] 8.4 Update `make test-all` to include the two new scripts
- [x] 8.5 `make deploy-pi` once UTM is green; run §12-equivalent kitchen-Pi manual smoke (Spotify stop → weather → confirm music stays off; false wake → confirm radio resumes)

  Deployed to kitchen Pi 2026-05-19. All three e2e scripts pass on the Pi: `wake-stop-live-e2e.sh` (no regression), `wake-false-wake-resume-e2e.sh` (resume within 2 s of cancel), `wake-stop-then-weather-e2e.sh` (stop survives follow-up listen cycle). Spotify-specific manual smoke deferred to opportunistic kitchen-Pi check (Spotify currently boots in degraded state — see `feedback_spotify_no_manual_refresh`).

## 9. Cleanup and archive

- [x] 9.1 Grep for residual `should_unpause_after` mentions in code and comments; remove
- [x] 9.2 Update `design/DESIGN.md` if it documents the old `should_unpause_after` mechanism
- [x] 9.3 Run `openspec verify --change playback-intent-state-machine` and address any spec/code drift
- [x] 9.4 Run `/opsx:archive playback-intent-state-machine` to merge deltas into main specs
