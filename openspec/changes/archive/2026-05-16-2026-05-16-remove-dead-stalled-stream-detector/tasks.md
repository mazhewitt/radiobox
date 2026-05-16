## 1. Resolver: delete the dead stalled-stream branch (vm)

- [x] 1.1 In `resolver/src/playback.ts`, remove the stalled-stream block inside `handlePlaybackTimeChange` — the `if (currentState.state === 'playing') { … }` body at lines 675–693. Keep `currentState.mediaTime = value` (line 672) and the outer `if (typeof value === 'number' && isFinite(value))` guard.
- [x] 1.2 Remove the module-level declarations only the dead branch uses: `lastPlaybackTime` (line 98), `lastPlaybackTimeUpdate` (line 99), `stalledStreamTimer` (line 82), and the `STALLED_STREAM_TIMEOUT_MS` constant (line 47).
- [x] 1.3 Remove the `startStalledTimer` and `clearStalledTimer` helpers (lines 754–767) and their call sites inside `transitionTo` (lines 741–745). The watchdog's `startWatchdogTimer` / `stopWatchdogTimer` calls in `transitionTo` are unaffected.
- [x] 1.4 Run `git grep -n 'STALLED_STREAM_TIMEOUT_MS\|lastPlaybackTime\|playback_stalled[^_]' resolver/` and confirm zero matches outside of historical comments. Update or remove any inline comments that still describe the 30-second mechanism.
- [x] 1.5 `cd resolver && npm run typecheck && npm run lint`.

## 2. Resolver tests: lock in watchdog as the sole stall path (vm)

- [x] 2.1 Add `resolver/tests/watchdog-sole-stall-path.test.ts`: drive the resolver into `state: 'playing'` against a fixture URL, freeze `currentState.mediaTime` (or feed property-change events that do not advance), and assert that on a stall the response path is the watchdog's — a `radiobox.span/v1` span with `stage: "resolver.mpv.respawn"` fires, and `error.message` (if reached on a second stall) contains `playback_stalled_repeatedly`. The test SHALL fail if the resolver enters `error` state with a message containing `playback_stalled` and NOT `playback_stalled_repeatedly`.
- [x] 2.2 Confirm `resolver/tests/watchdog-respawn.integration.test.ts` (existing) still passes unchanged.
- [x] 2.3 Run the full resolver test suite (`cd resolver && npm test`).

## 3. Spec delta and validation (repo)

- [x] 3.1 Confirm `openspec/changes/2026-05-16-remove-dead-stalled-stream-detector/specs/content-resolution-service/spec.md` carries the REMOVED + ADDED delta (see `proposal.md` Capabilities section). No `playback` or `live-radio` delta needed.
- [x] 3.2 Run `openspec validate 2026-05-16-remove-dead-stalled-stream-detector --strict` and resolve any errors.

## 4. Live validation (vm)

- [x] 4.1 `make deploy-utm && make verify-utm`. (Deploy clean; verify 50/51 — ZW6 fixture-mode wakeword fails, unrelated, tracked in `.scratch/asr-fast-path-missing-on-utm-makes-zw6-time-out/`. Change-relevant probes R2/S9/S10/S11 all PASS.)
- [x] 4.2 Start Radio 4 in alsa mode; let it run for ≥ 10 minutes; confirm no spurious transition to `error`. (11 consecutive `/state` samples 12:03–12:13 all `state:playing`, mediaTime advanced 82s → 683s, no error transition.)
- [x] 4.3 Force a stall (`pkill -STOP mpv` for longer than `RADIOBOX_PLAYBACK_STALL_MS`, then `pkill -CONT mpv` — or equivalent UTM-side stall fixture); confirm the watchdog respawn fires within ~6 seconds and `/state` recovers to `playing`. Confirm the resolver journal shows a `resolver.mpv.respawn` span and NOT a `playback_stalled` error. (SIGSTOP at 12:14:31; journal shows `stage:"resolver.mpv.respawn" reason:"stall" stall_ms:6015 consecutive:1 ok:true` at 12:14:40; `/state` back to `playing` with new `startedAt` 12:14:40.663Z; zero `playback_stalled` matches and zero error-level log lines in the window.)

## 5. Archive (repo)

- [x] 5.1 After merge, `openspec archive 2026-05-16-remove-dead-stalled-stream-detector`.
