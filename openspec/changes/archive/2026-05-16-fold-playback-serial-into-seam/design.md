## Context

The resolver service ([resolver/src/playback.ts](resolver/src/playback.ts)) owns a single mpv child process and a single Unix-socket IPC connection. Every public mutating function mutates one or both of `mpvProcess` (the child handle) and `currentState` (the state-machine value reported through `GET /state`), and most send commands through the shared IPC socket.

After the 2026-05-11 mpv-orphan incident on UTM, `startPlayback` and `stopPlayback` were wrapped in a serial queue (`playbackSerial`, [resolver/src/playback.ts:88](resolver/src/playback.ts#L88)) sourced from a generic helper in [resolver/src/serialize.ts](resolver/src/serialize.ts). That fixed the original race but the pattern was not extended to the four other public mutating functions added since:

- `pausePlayback` ([resolver/src/playback.ts:1009](resolver/src/playback.ts#L1009))
- `unpausePlayback` ([resolver/src/playback.ts:1038](resolver/src/playback.ts#L1038))
- `duckPlayback` ([resolver/src/playback.ts:1088](resolver/src/playback.ts#L1088))
- `restorePlayback` ([resolver/src/playback.ts:1142](resolver/src/playback.ts#L1142))

`duckPlayback` and `restorePlayback` are called from the orchestrator's voice-timers and wake-word ducking paths and overlap regularly with `startPlayback`/`stopPlayback` from `/play` and `/stop`. `pausePlayback`/`unpausePlayback` overlap less often but the failure mode is the same: IPC commands dispatched into a socket that `startPlayback` is in the middle of tearing down and replacing.

`serialize.ts`'s only production consumer is `playback.ts`. One unit test (`resolver/tests/unit/serialize.test.ts`) imports `createSerial` directly to verify the queue's mutual-exclusion and rejection-release properties — that test is deleted as part of this change, and its invariants reinstated against `playbackSerial` via a `__playbackSerialForTests` export seam.

## Goals / Non-Goals

**Goals:**

- Every public mutating function in the playback module runs through one serial queue. Two concurrent calls to any combination of {start, stop, pause, unpause, duck, restore} execute strictly in submission order.
- The queue is private to the playback module. Other modules cannot acquire it, cannot wrap their own work in it, and cannot accidentally re-introduce a parallel queue.
- Adding a new mutating playback op (seek, volume-set, queue-next) requires zero extra code at the callsite to be serialized — the function definition pattern carries the invariant.

**Non-Goals:**

- Read-only functions (`getState`, `getPlaybackDevice`, `validateAudioOut`, `__resetWatchdogStateForTests`, etc.) are not serialized — they only read snapshot state.
- The watchdog respawn path (`performWatchdogRespawn`) and the spawn-timeout `setTimeout` callback are out of scope. Both tear down `mpvProcess` (via `killMpv`) outside the queue, so a queued `pause` / `duck` / `unpause` / `restore` body sending an IPC command can still race the watchdog's kill. `performWatchdogRespawn` *does* call the public `startPlayback`, which queues correctly — but the bare `killMpv` immediately above the start call is unprotected. Closing this race requires wrapping the kill-then-respawn pair through the queue using the `*Body` variants and is filed as a follow-up at `.scratch/playback-watchdog-respawn-outside-queue/`. The expanded invariant claim in this change covers only caller-initiated mutations (HTTP route → public wrapper), not watchdog-initiated process lifecycle.
- No change to the public wire protocol (`POST /play`, `/pause`, `/stop`, `/state`) or to `playRoute.ts` request handlers.
- No change to the orchestrator. The serialization stays a resolver-local property; the orchestrator already issues mutations one HTTP request at a time per session.
- "Serialized by construction" for future mutating ops is convention-only. No lint rule, no type-level constraint, no test enforces that a newly-added `export async function` in `playback.ts` wraps through `playbackSerial`. The doc-comment on the queue declaration is the only safeguard.

## Decisions

### Decision 1: Inline `createSerial` into `playback.ts`, delete `serialize.ts`

The single-consumer rule applies. A generic primitive in its own module invites the next contributor to import it from a new file when they add an mpv operation in `browserPlayback.ts` or `bbcChallenge.ts` — re-creating exactly the caller-discipline failure mode this change is removing.

The replacement is ~10 lines (the closure body of `createSerial` plus the type alias) and lives next to the `playbackSerial` declaration. Tests that exist for `serialize.ts` move with it.

**Alternative considered:** keep `serialize.ts`, just rename the export to make its single intended use site clear (e.g. `createPlaybackSerial`). Rejected — the file would still be a public module exporting a callable function; the intent is captured better by inlining than by naming.

### Decision 2: Wrap each public mutating function with a thin entry-point, body stays a separate `*Body` function

This matches the existing pattern for `startPlayback` ([resolver/src/playback.ts:884-888](resolver/src/playback.ts#L884-L888)) and `stopPlayback` ([resolver/src/playback.ts:1178-1180](resolver/src/playback.ts#L1178-L1180)):

```ts
export async function pausePlayback(): Promise<PlaybackState> {
  return playbackSerial(() => pausePlaybackBody())
}

async function pausePlaybackBody(): Promise<PlaybackState> {
  // existing pause logic, unchanged
}
```

Keeping the body as a named function means tests that today call the public function continue to work (the queue just runs them serially), and the `*Body` form is callable from inside another already-serialized op without re-entering the queue if that ever becomes necessary (it doesn't today).

**Alternative considered:** higher-order wrapper that takes each function as input. Rejected — adds a layer of indirection for no payoff; the explicit `return playbackSerial(() => ...)` form is already idiomatic in this file.

### Decision 3: One queue for all six functions, not a per-operation queue

`duckPlayback` mutates `currentVolumePercent` and `preDuckVolumePercent` and sends `set_property volume` over IPC. `startPlayback` tears down and respawns the mpv child and the IPC socket. If duck and start ran on separate queues they could still race the IPC socket — duck dispatching `set_property` into a half-closed socket while start is mid-respawn. A single queue eliminates this class of bug for all six functions.

The cost is that ducks now wait behind any in-flight start/stop. Start is bounded by `SPAWN_TO_PLAYING_TIMEOUT_MS` (15s); stop is bounded by `KILL_GRACE_MS` (2s). The longest realistic queue-wait for a duck is therefore ~15s, and only when a duck arrives in the first second of a cold play. In practice ducks and plays don't overlap (duck fires on wake-word, play fires from the previous turn's `/play` which has completed by then).

**Alternative considered:** segregate "volume" ops (duck/restore) from "process lifecycle" ops (start/stop) into two queues, since duck doesn't touch `mpvProcess`. Rejected — duck still uses the IPC socket that start/stop owns.

### Decision 4: Add a contract test that exercises concurrent mutation

The serial invariant is only as good as its test. Add `resolver/test/playback.concurrent.test.ts` that:

1. Initializes the playback module in `audioOut=null` mode (no real mpv).
2. Fires N (≥10) concurrent promises calling a random mix of {start, stop, pause, unpause, duck, restore}.
3. Asserts the public state machine ends in a coherent state (one of `idle`, `stopped`, `playing`, `paused`) and that no operation throws an unhandled `IPC socket closed` or `mpvProcess is null` error.

`audioOut=null` mode is already exercised by existing tests (`nullAudioPlaybackActive` paths), so no new mpv harness is needed.

## Risks / Trade-offs

- **Risk:** A bug in the new serialization causes deadlock (e.g., duck called from inside startPlayback's body would deadlock). → **Mitigation:** the body functions stay named; if a future internal caller needs to invoke pause/duck while holding the queue, it calls `*Body` directly. Add a comment on `playbackSerial` documenting the no-reentrancy rule.

- **Risk:** Tests that previously assumed pause/duck could overlap with start now observe different timing. → **Mitigation:** scan existing playback tests for parallel mutation patterns before merging. None expected — the contract is single-request-per-session.

- **Trade-off:** Duck latency increases marginally (now waits behind in-flight start). Accepted — start is rare and bounded; duck-during-start is not a hot path. The wake-word loop's audible-ack budget is dominated by canned-WAV dispatch, not duck (`project_followup_canned_confirm_shortcircuit.md`).

- **Trade-off:** `serialize.ts` deletion is a breaking change for any external consumer. None exist; verified by grep at design time.
