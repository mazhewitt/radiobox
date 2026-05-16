## 1. Resolver: delete the dead stalled-stream branch (vm)

- [ ] 1.1 In `resolver/src/playback.ts`, remove the stalled-stream block inside `handlePlaybackTimeChange` — the `if (currentState.state === 'playing') { … }` body at lines 675–693. Keep `currentState.mediaTime = value` (line 672) and the outer `if (typeof value === 'number' && isFinite(value))` guard.
- [ ] 1.2 Remove the module-level declarations only the dead branch uses: `lastPlaybackTime` (line 98), `lastPlaybackTimeUpdate` (line 99), `stalledStreamTimer` (line 82), and the `STALLED_STREAM_TIMEOUT_MS` constant (line 47).
- [ ] 1.3 Remove the `startStalledTimer` and `clearStalledTimer` helpers (lines 754–767) and their call sites inside `transitionTo` (lines 741–745). The watchdog's `startWatchdogTimer` / `stopWatchdogTimer` calls in `transitionTo` are unaffected.
- [ ] 1.4 Run `git grep -n 'STALLED_STREAM_TIMEOUT_MS\|lastPlaybackTime\|playback_stalled[^_]' resolver/` and confirm zero matches outside of historical comments. Update or remove any inline comments that still describe the 30-second mechanism.
- [ ] 1.5 `cd resolver && npm run typecheck && npm run lint`.

## 2. Resolver tests: lock in watchdog as the sole stall path (vm)

- [ ] 2.1 Add `resolver/tests/watchdog-sole-stall-path.test.ts`: drive the resolver into `state: 'playing'` against a fixture URL, freeze `currentState.mediaTime` (or feed property-change events that do not advance), and assert that on a stall the response path is the watchdog's — a `radiobox.span/v1` span with `stage: "resolver.mpv.respawn"` fires, and `error.message` (if reached on a second stall) contains `playback_stalled_repeatedly`. The test SHALL fail if the resolver enters `error` state with a message containing `playback_stalled` and NOT `playback_stalled_repeatedly`.
- [ ] 2.2 Confirm `resolver/tests/watchdog-respawn.integration.test.ts` (existing) still passes unchanged.
- [ ] 2.3 Run the full resolver test suite (`cd resolver && npm test`).

## 3. Spec delta and validation (repo)

- [ ] 3.1 Confirm `openspec/changes/2026-05-16-remove-dead-stalled-stream-detector/specs/content-resolution-service/spec.md` carries the REMOVED + ADDED delta (see `proposal.md` Capabilities section). No `playback` or `live-radio` delta needed.
- [ ] 3.2 Run `openspec validate 2026-05-16-remove-dead-stalled-stream-detector --strict` and resolve any errors.

## 4. Live validation (vm)

- [ ] 4.1 `make deploy-utm && make verify-utm`.
- [ ] 4.2 Start Radio 4 in alsa mode; let it run for ≥ 10 minutes; confirm no spurious transition to `error`.
- [ ] 4.3 Force a stall (`pkill -STOP mpv` for longer than `RADIOBOX_PLAYBACK_STALL_MS`, then `pkill -CONT mpv` — or equivalent UTM-side stall fixture); confirm the watchdog respawn fires within ~6 seconds and `/state` recovers to `playing`. Confirm the resolver journal shows a `resolver.mpv.respawn` span and NOT a `playback_stalled` error.

## 5. Archive (repo)

- [ ] 5.1 After merge, `openspec archive 2026-05-16-remove-dead-stalled-stream-detector`.
