## ADDED Requirements

### Requirement: Resolver serializes all caller-initiated mutating playback operations

The resolver's playback module SHALL execute every public mutating playback operation initiated by an HTTP route handler through a single in-process FIFO queue (`playbackSerial`), such that no two caller-initiated mutating operations are ever in flight at the same time. The operations covered by this requirement are: starting playback, stopping playback, pausing, unpausing, ducking volume, and restoring volume — i.e. the public functions invoked from `playRoute.ts`.

The serialization SHALL be enforced inside the playback module, not by the HTTP route handlers or any external caller. Read-only operations (state queries, configuration getters) are NOT covered and MAY execute concurrently.

The watchdog respawn path (`performWatchdogRespawn` and the spawn-timeout `setTimeout` callback) is NOT covered by this requirement — those internal timers tear down `mpvProcess` outside the queue. Closing the watchdog race is tracked separately; see `.scratch/playback-watchdog-respawn-outside-queue/`.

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
