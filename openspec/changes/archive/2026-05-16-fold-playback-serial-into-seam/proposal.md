## Why

Commit 99e7888 fixed an mpv-orphan race (UTM, 2026-05-11) by routing `startPlayback` and `stopPlayback` through a `playbackSerial` queue inside `resolver/src/playback.ts`. Four other mutating playback operations added since — `pausePlayback`, `unpausePlayback`, `duckPlayback`, `restorePlayback` — were never wired through the queue. Today they race against `startPlayback`/`stopPlayback` and each other on the same `mpvProcess` reference and IPC socket. With Spotify routing now landed (`current_provider` switching) and voice-timers ducking active on every wake, concurrent mutation is no longer hypothetical: a wake-word duck that overlaps the tail of a `/play` can dispatch volume commands to a dead IPC socket, and a `/pause` arriving during respawn can leave `currentState` desynced from mpv.

The invariant "only one playback mutation at a time" lives in the *implementation* of two of the six public functions and is silently absent on the other four. This proposal makes the invariant structural at the seam — every public mutating function on the playback module runs through the serial queue — so the next mutating op (seek, volume-set, queue-next) can't forget.

Phase 3 — resolver lives in its own Quadlet container; this is a single-file internal refactor on the Linux VM target. No deployment, dependency, or content-tier changes.

## What Changes

- Apply `playbackSerial` wrapping to `pausePlayback`, `unpausePlayback`, `duckPlayback`, `restorePlayback` in [resolver/src/playback.ts](resolver/src/playback.ts), matching the existing pattern at `startPlayback` (line 884) and `stopPlayback` (line 1178).
- Inline `createSerial` into [resolver/src/playback.ts](resolver/src/playback.ts) as a module-private helper and delete [resolver/src/serialize.ts](resolver/src/serialize.ts). The only consumer is `playback.ts`; a separately exported primitive invites future callers to re-introduce caller-discipline serialization for new mpv operations elsewhere.
- Add a contract test that fires concurrent `start`/`stop`/`pause`/`unpause`/`duck`/`restore` calls and asserts the public state machine remains consistent (no orphaned mpv, no IPC commands to a dead socket).
- Update the playback capability spec with one new requirement: all public mutating operations on the playback module SHALL execute serially.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `playback`: add a requirement that all public mutating playback operations execute one-at-a-time so the `mpvProcess` reference, IPC socket, and `currentState` transitions cannot interleave.

## Impact

- **Code**: [resolver/src/playback.ts](resolver/src/playback.ts) (wrap 4 functions, inline `createSerial`), [resolver/src/serialize.ts](resolver/src/serialize.ts) (delete).
- **Tests**: new contract test under `resolver/tests/` exercising concurrent mutation; the existing `resolver/tests/unit/serialize.test.ts` unit test (the only non-`playback.ts` consumer of `serialize.ts`) is deleted, its mutual-exclusion and rejection-release assertions reinstated against `playbackSerial` via a `__playbackSerialForTests` seam.
- **Deployment**: rebuild and redeploy the resolver Quadlet image; no Pi/UTM provisioning changes.
- **Risk**: low. Pause/duck/restore become slightly more ordered with respect to start/stop, which is the intended behavior. No public API or wire-protocol change.
- **Closes**: `.scratch/architecture-deepening/03-playback-serial-invariant.md` (with the corrected scope — the scratch note assumed `playRoute.ts` was the caller threading `createSerial`; today the leak is inside `playback.ts` itself).
