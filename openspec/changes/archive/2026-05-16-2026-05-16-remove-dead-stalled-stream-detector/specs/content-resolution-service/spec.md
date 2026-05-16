## REMOVED Requirements

### Requirement: Resolver detects mpv start failures and stalls

**Reason**: The requirement bundled a working 15-second spawn-to-playing timeout with a 30-second mid-stream stalled-stream timer that is structurally unreachable in `resolver/src/playback.ts` `handlePlaybackTimeChange` — the `lastPlaybackTime` anchor is set once at first `playing` event and never advanced, so the `timeDelta < 0.5` branch that would reach `transitionTo('error', 'playback_stalled')` cannot fire for any normally-advancing stream. Mid-stream stall recovery is now owned solely by the `playback` capability's "Resolver detects mid-stream playback stalls and recovers automatically" requirement, which already runs in production with kill-respawn-then-error-on-second-stall semantics.

**Migration**: Operators and tests SHALL NOT expect a `playback_stalled` error (without the `_repeatedly` suffix) under any condition; that error message is removed along with the dead branch. The stall-class error contract is now `playback_stalled_repeatedly` from the `playback` capability's watchdog. The 15-second `playback_failed_to_start` contract is preserved under the new requirement below.

## ADDED Requirements

### Requirement: Resolver detects mpv start failures

The resolver SHALL enforce a *spawn-to-playing* timeout of 15 seconds on the running mpv child: mpv must report `idle-active=false` within this window after spawn. On timeout, the resolver SHALL kill mpv and transition state to `error` with typed error kind `playback_failed_to_start`.

Mid-stream stall detection and recovery is specified by the `playback` capability's "Resolver detects mid-stream playback stalls and recovers automatically" requirement; this requirement does not carry a stalled-stream clause.

#### Scenario: mpv that never starts playing is killed

- **WHEN** an mpv child is spawned for a stream URL that mpv cannot fetch (e.g. 403 with no session)
- **AND** 15 seconds elapse without mpv reporting `idle-active=false`
- **THEN** the resolver kills mpv
- **AND** `GET /state` reports `{ "state": "error", "reason": "playback_failed_to_start", "message": "..." }`

#### Scenario: Unexpected mpv exit transitions state to error

- **WHEN** mpv exits non-zero (or with a non-zero signal) while the resolver expects it to be playing
- **THEN** the resolver's SIGCHLD handler captures the exit code
- **AND** `GET /state` reports `{ "state": "error", "reason": "playback_exited", "message": "mpv exited with code <n>" }`
