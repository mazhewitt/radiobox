## Why

The resolver has two mid-stream stall detectors in `resolver/src/playback.ts`:

1. A 6-second **watchdog** (`evaluateWatchdogTick`, lines 170–233) that respawns mpv once on a stall, then transitions to `error` with `playback_stalled_repeatedly` on a second stall within 30 seconds. This is specced by the `playback` capability's "Resolver detects mid-stream playback stalls and recovers automatically" requirement and is the path actually firing on the Pi today.

2. A 30-second **stalled-stream timer** inside `handlePlaybackTimeChange` (lines 667–695) that, in the spec, kills mpv and transitions to `error` with `playback_stalled` — no respawn. This is specced by the `content-resolution-service` capability's "Resolver detects mpv start failures and stalls" requirement.

The 30-second detector is **structurally unreachable**. Its anchor variable `lastPlaybackTime` is set once in the `else` branch at line 690 on the first playback-time event after entering `playing`, and is never reassigned. The `else` branch at lines 685–687 advances `lastPlaybackTimeUpdate` (the wall-clock anchor) on every progress tick but does NOT advance `lastPlaybackTime`. So `value - lastPlaybackTime` (`timeDelta`) is monotonically growing for any normally-advancing stream, and the `timeDelta < 0.5` branch — the only path that reaches the 30-second `transitionTo('error', 'playback_stalled')` — never fires under live playback.

The watchdog at the same file correctly advances `lastAdvancingPlaybackTime` on every observed progress tick (line 191) and works as specced. The `live-radio` capability's "Live-radio playback recovers from mid-stream stalls without user intervention" requirement already defers to the `playback` watchdog (kill-and-respawn), consistent with runtime behaviour and inconsistent with the `content-resolution-service` kill-and-error clause.

This change removes the dead code and the spec clause that codifies it. The risk it eliminates is **drift**: a future contributor who reads either the 30-second source or the `content-resolution-service` requirement will believe a kill-and-error backstop exists. It does not. Concretely, anyone who disables the watchdog by setting `RADIOBOX_PLAYBACK_STALL_MS=0` (already a documented operation per `playback` spec scenario "Watchdog can be disabled via env") would find the resolver hangs silently on a stall rather than falling back to the 30-second timer.

This is a Phase 3 change. Resolver-only. No behaviour change at runtime — the deleted branch never fires.

## What Changes

- **BREAKING (spec only)**: Remove the stalled-stream clause from `content-resolution-service`'s "Resolver detects mpv start failures and stalls" requirement and its `Scenario: A stalled stream is killed and surfaced as error`. The 15-second spawn-to-playing timeout in the same requirement is preserved verbatim — it is a separate, working mechanism (`spawnTimeoutTimer` in `startPlaybackBody`).
- Stall recovery is now owned solely by the `playback` capability's watchdog requirement. The renamed `content-resolution-service` requirement carries an explicit cross-reference.
- Delete the stalled-stream detection branch inside `handlePlaybackTimeChange` (resolver/src/playback.ts lines 675–693). The function becomes attribute-only: `currentState.mediaTime = value`.
- Delete the module-level state used only by the dead branch: `lastPlaybackTime`, `lastPlaybackTimeUpdate`, `stalledStreamTimer`, the `STALLED_STREAM_TIMEOUT_MS` constant, and the `startStalledTimer` / `clearStalledTimer` helpers plus their call sites in `transitionTo`.
- Add a resolver regression test that exercises the watchdog as the sole stall path and asserts no `playback_stalled` error (without the `_repeatedly` suffix) is reachable from a frozen `playback-time`.
- No `playback/spec.md` or `live-radio/spec.md` delta required — both already match the watchdog-only post-change behaviour.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `content-resolution-service`: the "Resolver detects mpv start failures and stalls" requirement is replaced by a narrower "Resolver detects mpv start failures" requirement that covers only the 15-second spawn-to-playing timeout. The mid-stream stall clause and its scenario are removed; the requirement now cross-references the `playback` capability's watchdog requirement for stall recovery semantics.

## Impact

**Code**
- `resolver/src/playback.ts` — delete ~30 lines (dead branch + supporting module state + helpers).

**Tests**
- `resolver/tests/` — add `watchdog-sole-stall-path.test.ts` (or equivalent) asserting the watchdog respawn span fires when `playback-time` freezes; assert no test relies on the `playback_stalled` error message. Existing watchdog tests under the `playback` spec's scenarios should pass unchanged.

**Specs**
- `openspec/specs/content-resolution-service/spec.md` — one requirement narrowed (one clause + one scenario removed; cross-reference added).

**Deployment / runtime**
- No deployment change. No env-var change. No image change.
- No behaviour change at runtime — the deleted branch never fired. Stall recovery on UTM and Pi continues to be the watchdog's kill-and-respawn path.

**Phase / tier / target**
- Phase 3. Resolver container on VM and Pi. No VPN dependency for the change itself.

**Risk**
- Minimal. The only failure mode is a test that asserted the dead-branch error message (`playback_stalled` without `_repeatedly`) — there is no such test in the current suite, but Task 1.4 grepping for `playback_stalled` is the gate.

**Out of scope**
- Splitting attribute mutation from state transitions (one `updateState` chokepoint). Real smell, larger scope — left as a follow-up.
- The `browserPlayback.ts` re-export confusion at `playback.ts:1282–1289`. Unrelated to stall handling.
- Other architecture-review candidates surfaced during exploration: Tier-as-real-seam, post-listen-flow consolidation, external-process-adapter shape, readable-activations buffer, BBC-site-model naming, moving orchestrator-only types out of `radiobox-common`, test reorganisation by capability. None directly affect stall detection.
