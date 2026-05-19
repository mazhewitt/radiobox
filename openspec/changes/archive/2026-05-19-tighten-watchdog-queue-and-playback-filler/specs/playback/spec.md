## MODIFIED Requirements

### Requirement: Resolver serializes all caller-initiated mutating playback operations

The resolver's playback module SHALL execute every public mutating playback operation initiated by an HTTP route handler through a single in-process FIFO queue (`playbackSerial`), such that no two caller-initiated mutating operations are ever in flight at the same time. The operations covered by this requirement are: starting playback, stopping playback, pausing, unpausing, ducking volume, and restoring volume — i.e. the public functions invoked from `playRoute.ts`.

The serialization SHALL be enforced inside the playback module, not by the HTTP route handlers or any external caller. Read-only operations (state queries, configuration getters) are NOT covered and MAY execute concurrently.

Internal timer-driven teardowns (watchdog respawn, spawn-to-playing timeout) are covered by the separate "Watchdog and spawn-timeout teardowns execute through the playback queue" requirement below — those paths MUST NOT tear down `mpvProcess` or close the IPC socket outside `playbackSerial`.

#### Scenario: Queue admits at most one in-flight operation

- **WHEN** ten callbacks each holding a real async yield (`await`) are submitted concurrently to `playbackSerial`
- **THEN** at no point during execution are two callbacks past their first yield simultaneously
- **AND** an in-flight counter incremented at entry and decremented after the yield never exceeds 1

#### Scenario: Rejection of one queued callback does not block subsequent callbacks

- **WHEN** two callbacks are submitted concurrently to `playbackSerial`, the first of which rejects with an error
- **THEN** the first call's promise rejects with that error
- **AND** the second call's promise resolves normally
- **AND** the queue does not hang

#### Scenario: Concurrent stop and pause leave the state machine coherent

- **WHEN** `stopPlayback()` and `pausePlayback()` are invoked in the same event-loop tick
- **THEN** they execute in submission order, one after the other
- **AND** the final value of `getState().state` is one of `idle`, `stopped`, `playing`, or `paused`
- **AND** neither call throws an error referring to a null `mpvProcess` or a closed IPC socket

#### Scenario: Read-only operations are not blocked by mutations

- **WHEN** `startPlayback()` is mid-flight (spawning mpv, waiting for `playback-time` to advance)
- **AND** `getState()` is called from a concurrent request
- **THEN** `getState()` returns immediately with the current snapshot
- **AND** does NOT wait for the start to complete

#### Scenario: New mutating operations are wrapped by convention, not enforcement

- **WHEN** a developer adds a new public mutating function to the playback module (for example, `seekPlayback` or `setVolume`)
- **THEN** the documented convention at the `playbackSerial` declaration directs them to wrap it through the queue using the public-wrapper / `*Body` pattern established by `startPlayback` and `stopPlayback`
- **AND** this convention is NOT enforced by lint, type-check, or test — correctness depends on the author following the documented pattern

## ADDED Requirements

### Requirement: Watchdog and spawn-timeout teardowns execute through the playback queue

The resolver's playback module SHALL execute the watchdog-driven respawn (`performWatchdogRespawn`) and the spawn-to-playing timeout's mpv teardown (`spawnTimeoutTimer`'s `setTimeout` callback) through `playbackSerial`, such that no internal timer-driven kill of `mpvProcess` (or close of the mpv IPC socket) can be in flight at the same time as a queued caller-initiated mutator body (`pausePlaybackBody`, `unpausePlaybackBody`, `duckPlaybackBody`, `restorePlaybackBody`, `startPlaybackBody`, `stopPlaybackBody`).

Implementation pattern: the kill-then-respawn sequence inside `performWatchdogRespawn` SHALL run inside a single `playbackSerial(...)` body that calls an internal non-queueing kill helper (e.g., `killMpvInternal`) followed by `startPlaybackBody`, so the body does not re-enter the queue. The spawn-timeout callback SHALL schedule its kill through the same internal helper, also wrapped through `playbackSerial`.

The `watchdogRespawnInFlight` guard against double-firing the watchdog SHALL be preserved; the queue handles the inter-op race, the flag handles the intra-watchdog double-fire case.

#### Scenario: Duck during watchdog respawn does not surface an IPC-on-closed-socket error

- **WHEN** a watchdog tick fires `performWatchdogRespawn` while playback is `playing`
- **AND** in the same event-loop tick, a queued `duckPlayback` body is mid-`sendIpcCommand` to the mpv IPC socket
- **THEN** the duck body and the watchdog respawn body execute in submission order, one after the other
- **AND** the duck body's IPC call completes (or fails with a normal mpv error) before the watchdog kills `mpvProcess`
- **AND** the resolver log does NOT contain `IPC command failed: write EPIPE` or `IPC command failed: socket closed` attributable to this interleaving

#### Scenario: Watchdog respawn waits for an in-flight pause body

- **WHEN** `pausePlayback` is in flight (its body is past its first await but has not returned)
- **AND** a watchdog tick decides to respawn
- **THEN** the watchdog respawn body waits for the pause body to complete before issuing `killMpv`
- **AND** after both bodies complete, `getState().state` is coherent (either `paused` from the pause body's completion, or `playing` from the respawn's `startPlayback`, depending on submission order) and not stuck mid-transition

#### Scenario: Spawn-to-playing timeout teardown runs through the queue

- **WHEN** `startPlayback` is in flight and the spawn-to-playing `setTimeout` fires (mpv did not reach `playing` within `SPAWN_TO_PLAYING_TIMEOUT_MS`)
- **AND** in the same event-loop tick, a queued `stopPlayback` body has just started
- **THEN** the spawn-timeout's kill-mpv path is queued through `playbackSerial` and waits for the stop body to complete
- **AND** the resolver does not attempt to kill `mpvProcess` while the stop body is using it
- **AND** the resulting state transition surfaces `playback_failed_to_start` only if the start was still in `loading` when the spawn-timeout body actually runs (not based on a stale snapshot)

#### Scenario: Watchdog double-fire is still suppressed

- **WHEN** a second watchdog tick fires while a first watchdog respawn body is queued and not yet complete
- **THEN** the second tick observes `watchdogRespawnInFlight == true` and short-circuits without queuing a second respawn
- **AND** only one respawn body is ever submitted to `playbackSerial` per stall event
