# Watchdog respawn tears down mpv outside the playback serial queue

Status: ready-for-agent
Reported: 2026-05-16
Reporter: mazda
Source: critic review of fold-playback-serial-into-seam (Blocker 2)
Risk: Medium

## Problem

`performWatchdogRespawn` in [resolver/src/playback.ts](../../resolver/src/playback.ts) (around line 305) calls `await killMpv(...)` then `await startPlayback(ref)`. The `startPlayback` call queues correctly through `playbackSerial`, but the bare `killMpv` immediately above it runs outside the queue. The `spawnTimeoutTimer` callback at the same site shares the same bug — it calls `killMpv` from a `setTimeout` without queuing.

After `fold-playback-serial-into-seam` landed, the six caller-initiated mutating ops (`startPlayback` / `stopPlayback` / `pausePlayback` / `unpausePlayback` / `duckPlayback` / `restorePlayback`) all serialize through `playbackSerial`. But the watchdog can tear down `mpvProcess` and the IPC socket while a queued `pause` / `duck` body is mid-`sendIpcCommand`. The queued body then dispatches IPC on a closed socket and either swallows the rejection or surfaces a confusing "EPIPE" error.

## Why this matters

Before the parent change, this race existed only against `startPlayback` and `stopPlayback` (also serialized). The widened queue made the race wider — now any of four additional ops can be victim. The expanded invariant claim in the parent change is therefore not fully delivered for watchdog-triggered respawns.

## Symptoms to watch for

- Resolver log lines along the lines of `IPC command failed: write EPIPE` or `socket closed` during a `/volume/duck` or `/pause` that happens to coincide with a watchdog tick.
- Inconsistent `getState()` after a watchdog-driven respawn: `mpvProcess` reset but `currentState.state` left at `paused` or `playing` because the in-flight body never observed the kill.
- Sporadic Pi-only failures during long radio sessions (watchdog tick + duck-on-wake overlap), unreproducible on UTM where ducks rarely trigger.

## Proposed approach

Wrap the kill-then-respawn pair in `performWatchdogRespawn` through `playbackSerial`, using `*Body` variants internally to avoid re-entering the queue:

```ts
async function performWatchdogRespawn(ref: ContentRef): Promise<void> {
  await playbackSerial(async () => {
    await killMpvInternal('SIGTERM')   // a non-queue variant of killMpv
    await new Promise(r => setTimeout(r, WATCHDOG_RESPAWN_SETTLE_MS))
    await startPlaybackBody(ref, getAudioOut())
  })
}
```

The spawn-timeout callback needs the same treatment: schedule the kill-and-cleanup through the queue rather than firing `killMpv` from a bare `setTimeout`.

## Files

- [resolver/src/playback.ts](../../resolver/src/playback.ts) — `performWatchdogRespawn` (~line 305) and `spawnTimeoutTimer` setup (~line 982).
- [resolver/tests/unit/watchdog.test.ts](../../resolver/tests/unit/watchdog.test.ts) — extend with a test that fires a duck during a watchdog respawn and asserts no IPC-on-closed-socket error surfaces.

## Out of scope (intentionally)

- The `playRoute.ts` `onSend` Fastify hook does not need any change; it does not call playback mutators.
- mpv property-change event handlers also do not currently call mutators.

## Notes

This was deferred from `fold-playback-serial-into-seam` to keep that change scoped to the public-API surface. The parent change's design.md non-goal section now references this scratch issue.
