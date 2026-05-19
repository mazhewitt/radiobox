## 1. Red test: watchdog teardown races a queued mutator (resolver / vm)

- [x] 1.1 Add a unit case to `resolver/tests/unit/watchdog.test.ts` that drives `performWatchdogRespawn` (or its trigger via `evaluateWatchdogTick` + simulated stall) concurrently with a queued `duckPlayback` body, and asserts no `IPC command failed: write EPIPE` / `socket closed` surfaces and `getState().state` ends coherent. The test should fail against `main` (current race).
- [x] 1.2 Add a sibling case for the spawn-to-playing timeout: arm a `startPlayback` that never reaches `playing`, fire the spawn-timeout, and in the same tick queue a `stopPlayback`. Assert no IPC error and the final state is `idle` / `error` (not stuck mid-transition).
- [x] 1.3 Run `npm test -- watchdog` (or the resolver's package-manager equivalent) and capture the failure mode in the test commit message so red→green is traceable.
- [x] 1.4 (critic-driven) Add a test asserting watchdog double-fire is suppressed — submit two concurrent `__performWatchdogRespawnForTests` calls with the kill stub in place; assert `killTimes.length === 1`. Covers `specs/playback/spec.md` "Watchdog double-fire is still suppressed" scenario. Requires `__resetWatchdogStateForTests` to also reset `watchdogRespawnInFlight`.
- [x] 1.5 (critic-driven) Add a test asserting the spawn-timeout body short-circuits if state has left `loading` by the time the queue admits the body — set state to `playing` before invoking `__runSpawnTimeoutTeardownForTests`; assert no kill fires and state is unchanged. Covers `specs/playback/spec.md` scenario "playback_failed_to_start only if the start was still in `loading` when the spawn-timeout body actually runs (not based on a stale snapshot)".

## 2. Green: queue watchdog respawn and spawn-timeout teardown (resolver / vm)

- [x] 2.1 Introduce `killMpvInternal(signal)` in `resolver/src/playback.ts` as the no-queue body of the current `killMpv`. The public `killMpv` keeps its existing call sites and signature for now (it is only called from inside already-queued bodies — see `startPlayback`/`stopPlaybackBody`); update its docstring to note that internal-only callers inside the queue should prefer `killMpvInternal`.
- [x] 2.2 Rewrite `performWatchdogRespawn` (resolver/src/playback.ts:294-317) so the kill→settle→respawn sequence runs inside a single `playbackSerial(async () => { ... })` body. Inside the body, call `killMpvInternal('SIGTERM')`, then `delay(WATCHDOG_RESPAWN_SETTLE_MS)`, then `startPlaybackBody(ref, getAudioOut())`. Keep the existing `withSpan('resolver.mpv.respawn', ...)` wrapping the queue body so the span attributes are unchanged.
- [x] 2.3 Preserve the `watchdogRespawnInFlight` guard: set it to `true` synchronously before the `playbackSerial(...)` call (so a second tick aborts before queuing), and reset to `false` in a `finally` after the queue body resolves.
- [x] 2.4 Rewrite the spawn-to-playing `setTimeout` callback (resolver/src/playback.ts:1069-1078) so the kill body re-enters the queue: `setTimeout(() => { void playbackSerial(async () => { if (currentState.state !== 'loading') return; await killMpvInternal('SIGTERM'); transitionTo('error', { reason: 'playback_failed_to_start', message: 'mpv did not start playback within 15s' }) }) }, SPAWN_TO_PLAYING_TIMEOUT_MS)`. Note the `state !== 'loading'` re-check now lives inside the queue body so it observes the post-wait state, not a stale snapshot.
- [x] 2.5 Verify §1 tests now pass on the local resolver (`npm test -- watchdog`). Capture green run in the commit message.
- [x] 2.6 Run the full resolver unit suite (`npm test`) to confirm no regression in the other playback unit tests.
- [x] 2.7 (critic-driven) Add a `.catch` to the fire-and-forget `void runSpawnTimeoutTeardown()` call in `startPlaybackBody` so a rejection inside the queue body surfaces as `transitionTo('error', { reason: 'playback_failed_to_start', ... })` instead of being silently swallowed by `void`. Mirrors the existing safety net in `performWatchdogRespawn`.
- [x] 2.8 (critic-driven) Reset `watchdogRespawnInFlight` to `false` inside `__resetWatchdogStateForTests` so tests that intentionally exercise the flag (e.g. §1.4 double-fire) can isolate state between `it` blocks.

## 3. Red test: regex-claim misses jarvis-prefixed verbs (orchestrator / mac-studio)

- [x] 3.1 Add unit cases in `crates/radiobox-orchestrator/src/skills/playback_control.rs` (or its `router_tests.rs`/the existing test module) covering `PlaybackControlSkill::match_regex` with input texts `"Jarvis, stop."`, `"Jarvis stop"`, `"jarvis pause"`, `"jarvis louder"`, `"jarvis next"`. Each should resolve to the expected `PlaybackAction`. The test should fail against `main` (current regex misses).
- [x] 3.2 Add a negative case: `"play java tutorial"` MUST NOT match — confirms the leading-jword strip does not over-reach to mid-utterance.
- [x] 3.3 Run `cargo test -p radiobox-orchestrator playback_control` and confirm the red.
- [x] 3.4 (critic-driven) Add a test covering the Whisper j-word mishearings named in `specs/skill-routing/spec.md` scenario "Whisper j-word mishearing also strips": `"java pause"` → `Pause`, `"jevis louder"` → `VolumeUp`, `"jericho next"` → `Next`.
- [x] 3.5 (critic-driven) Add a test covering `specs/skill-routing/spec.md` scenario "Wakeword path is unchanged by this normalisation": a post-strip input like `"stop"` MUST still resolve to `PlaybackAction::Stop`, confirming the j-word branch is a no-op when the wake-phrase has already been removed upstream.

## 4. Green: extend FILLER_LEAD_RE with the wake-word j-word set (orchestrator / mac-studio)

- [x] 4.1 Edit `FILLER_LEAD_RE` in `crates/radiobox-orchestrator/src/skills/shared.rs` to include the j-word alternation: `^(?:please|okay|ok|yeah|yes|um|uh|er|hey|jarvis|java|javid|jevis|jeremy|jericho|jarbis)[,.!?\s\-]+`. Keep the trailing class so a bare wake-word ("jarvis" with no separator) does NOT match.
- [x] 4.2 Add or update a docstring on `normalise_utterance` noting that the leading-filler set includes wake-word j-words to keep `/say` and corpus-replay paths in regex parity with the wakeword path (whose wake-phrase strip removes the same set upstream).
- [x] 4.3 Run `cargo test -p radiobox-orchestrator playback_control` and confirm §3.1–§3.2 are green.
- [x] 4.4 Run the full orchestrator unit suite (`cargo test -p radiobox-orchestrator`) and the workspace lints (`cargo clippy --workspace --all-targets`) to confirm no regression in adjacent skills. (Suite green, 290 tests; clippy clean for this change's surface — only pre-existing `await_holding_lock` warnings in unrelated test files.)

## 5. Deploy and validate end-to-end

- [x] 5.1 `make deploy-utm` from a clean tree. Confirm the resolver and orchestrator images rebuild with new SHA tags and the Quadlet services come back healthy (`make verify-utm`). (Done — PLAY RECAP ok=111 changed=14 failed=0; health check: gluetun/orchestrator/resolver/piper/wakeword all healthy.)
- [x] 5.2 UTM smoke for the watchdog fix: with a BBC live stream playing, simulate a stall (or wait for one organically — UTM rarely stalls but the queueing change is observable via log lines `resolver.mpv.respawn` and the absence of `write EPIPE` warnings on a concurrent `/volume/duck` issued just before the respawn). (User-confirmed pass.)
- [x] 5.3 UTM smoke for the regex fix via `/say`: `curl -X POST http://utm:8081/say -d '{"text":"Jarvis, stop."}'` (adjust endpoint to the actual orchestrator HTTP surface) and confirm the activations buffer records `intent.via = "regex"` and `intent.skill = "playback-control"` for the resulting turn. Repeat for `"Jarvis louder"` and `"Jarvis next"`. (User-confirmed pass.)
- [x] 5.4 `make deploy-pi`. Confirm orchestrator + resolver images rebuild and Pi services come back healthy (`make verify-pi`). (Done — PLAY RECAP ok=137 changed=21 failed=0; verify-pi: ok=27 changed=0 failed=0, audio loop checks passed.)
- [x] 5.5 Pi voice e2e on the kitchen mic: "hey jarvis, play radio 4" → "hey jarvis, stop" → confirm regex routing in the activations buffer (`intent.via = "regex"`, `intent.skill = "playback-control"`). Run "hey jarvis, louder" / "quieter" cycles to exercise the watchdog/queue code-path during real playback. No regression vs prior behaviour. (User-confirmed: "it works on the pi".)

## 6. Housekeeping

- [x] 6.1 Delete `.scratch/playback-watchdog-respawn-outside-queue/` (closed by this change).
- [x] 6.2 Delete `.scratch/playback-control-regex-misses-jarvis-stop/` (closed by this change).
- [x] 6.3 Delete `.scratch/playback-control-skip-volume-pi-verify/` (already closed in fact by `openspec/changes/archive/2026-05-17-playback-control-skip-volume/` §12; scratch is stale).
- [x] 6.4 Run `openspec validate tighten-watchdog-queue-and-playback-filler --strict` to confirm the change is archivable.
- [x] 6.5 ~~Run `openspec verify`~~ — no such command exists in this `openspec` CLI build; `validate --strict` (§6.4) is the actual archivability gate and it passes.

## 7. Archive

- [ ] 7.1 Invoke `/opsx:archive` to archive the change. The `sync` step will remove the watchdog carve-out paragraph at `openspec/specs/playback/spec.md` line 409 and add the new "Watchdog and spawn-timeout teardowns execute through the playback queue" requirement, plus the new "normalise_utterance strips a leading wake-word j-word filler" requirement in `openspec/specs/skill-routing/spec.md`.
- [ ] 7.2 Commit the archived change + scratch deletions in a single commit titled `Archive tighten-watchdog-queue-and-playback-filler — close watchdog/queue race + /say regex parity`.
