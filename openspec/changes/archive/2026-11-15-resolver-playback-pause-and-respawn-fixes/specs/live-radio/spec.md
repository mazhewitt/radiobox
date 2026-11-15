## ADDED Requirements

### Requirement: A paused live-radio session stays silent through stall recovery

While a session is paused (by the user, or by the orchestrator's pause for the listen window on every wake), stall recovery SHALL NOT start audible playback. That includes the case where a stall episode is in progress and a respawn is booked or owed. A `/pause` that arrives while a backoff respawn is booked SHALL take effect: `/pause` and `/state` report `paused`. A later `/unpause` SHALL resume the same content without a new `/play`. The stall episode's `consecutive` count and 10-minute ceiling SHALL be kept across the pause, as for a pause of a playing stream.

#### Scenario: A wake during a booked backoff respawn pauses it

- **WHEN** a stall episode is in progress and a backoff respawn is booked (`/state` reports `loading`)
- **AND** the resolver receives `/pause` (for example the orchestrator's listen-window pause on a wake)
- **THEN** `/pause` and `/state` report `paused`
- **AND** no audio starts while the session stays paused, including when the booked respawn's backoff step elapses
- **AND** a later `/unpause` resumes the same station without a new `/play`
- **AND** the episode's `consecutive` count and 10-minute ceiling are kept

#### Scenario: mpv exits or ends while paused inside a stall episode

- **WHEN** a stall episode is in progress
- **AND** the stream is paused
- **AND** mpv exits, goes idle, or reaches end of stream
- **THEN** no respawn starts audible playback while the session stays paused
- **AND** `/state` keeps reporting `paused`
- **AND** a later `/unpause` respawns and resumes the same content
- **AND** the episode's `consecutive` count and 10-minute ceiling are kept

### Requirement: A resolver-initiated mpv replacement is not a failed recovery attempt

When the resolver itself kills mpv in order to replace it (a zone switch, a live-shim swap, a rewind or back-to-live seek, or a watchdog respawn), the killed process's exit SHALL NOT count as a failed stall-recovery attempt. It SHALL NOT book a backoff respawn or advance the stall episode's `consecutive` count. Inside or outside a stall episode, `/state` SHALL NOT report `error` (`playback_exited`) for that exit while the replacement is being spawned. If the replacement fails before a new mpv is spawned, `/state` SHALL NOT keep reporting the killed stream: inside a stall episode the failure SHALL count as one more failed attempt, otherwise `/state` SHALL report `error`.

#### Scenario: A zone switch during a stall episode replaces mpv once

- **WHEN** a stall episode is in progress
- **AND** the user switches the content zone, so the resolver kills mpv and respawns it on the new zone
- **THEN** exactly one replacement mpv runs on the new zone
- **AND** no backoff respawn is booked by the killed mpv's exit
- **AND** the episode's `consecutive` count is not advanced by the switch

#### Scenario: A replacement outside a stall episode never reports an error

- **WHEN** no stall episode is in progress
- **AND** the resolver kills mpv to replace it (for example the user switches the content zone, or the watchdog respawns a stalled stream)
- **THEN** `/state` does not report `error` with `playback_exited` at any point between the kill and the new mpv's spawn
- **AND** `/state` reaches `loading` and then `playing` on the replacement

#### Scenario: A replacement that fails before its new mpv spawns does not keep reporting the killed stream

- **WHEN** the resolver kills mpv to replace it (for example the user switches the content zone, plays something new, or rewinds from live)
- **AND** the replacement fails before a new mpv is spawned (for example the BBC cookie jar cannot be read while the browser relaunches)
- **THEN** `/state` does not keep reporting the killed stream as `playing`
- **AND** inside a stall episode the failure counts as one more failed attempt, and the episode's next backoff respawn is booked
- **AND** outside a stall episode `/state` reports `error`

### Requirement: A newer mpv replacement supersedes an older one

The resolver SHALL replace mpv at most once for each cause. When another replacement (a `/seek` stream swap, or a zone switch) replaces mpv while a backoff respawn is booked, or after the watchdog has decided a stall respawn that has not run yet, the older respawn SHALL NOT replace the newer mpv. A booked respawn SHALL NOT absorb the newer mpv's exit as a duplicate of its own failed attempt: `/state` SHALL NOT keep reporting `playing` once the newer mpv has exited. A zone switch while the booked respawn's mpv has already exited SHALL leave that booked respawn as the one replacement, on the new zone. When the newer mpv has already exited by the time the older respawn runs, the older respawn SHALL still replace it, so playback recovers, unless the session was stopped meanwhile. A respawn that a newer replacement supersedes is not an attempt of the stall episode: it SHALL emit no `resolver.mpv.respawn` span, and the next respawn's `attrs.consecutive` SHALL be one higher than the last span emitted (1 when none was).

#### Scenario: A seek while a backoff respawn is booked supersedes the booking

- **WHEN** a stall episode is in progress and a backoff respawn is booked (`/state` reports `loading`)
- **AND** the user rewinds from live or asks for "back to live", and the resolver swaps streams for the `/seek`
- **THEN** the booked respawn does not replace the stream the seek started
- **AND** if that stream's mpv then exits, `/state` does not keep reporting `playing`

#### Scenario: A stall confirmed during a zone switch does not replace the rerouted stream

- **WHEN** the user switches the content zone while live-radio playback is frozen
- **AND** the watchdog confirms the stall while the switch is still in progress (for example while the living-room AirPlay session starts)
- **THEN** exactly one replacement mpv runs, on the new zone
- **AND** the watchdog's respawn does not kill it afterwards

#### Scenario: A zone switch while a backoff respawn is booked replaces mpv once

- **WHEN** a stall episode is in progress and a backoff respawn is booked
- **AND** the user switches the content zone
- **THEN** exactly one replacement mpv runs on the new zone: the zone switch's, or, when the old mpv has already exited, the booked respawn's
- **AND** no replacement kills a fresher one

#### Scenario: A rerouted stream that dies during the zone switch is still recovered

- **WHEN** the watchdog confirms a stall while a zone switch is still in progress
- **AND** the rerouted mpv exits before the switch finishes (for example it loses the audio-init race while the switch moves the Spotify streams)
- **THEN** the watchdog's respawn replaces the dead mpv, on the new zone
- **AND** `/state` ends `playing`, not `error`

#### Scenario: A superseded respawn is not counted

- **WHEN** a zone switch supersedes a stall respawn the watchdog has decided, or a backoff respawn that is booked
- **AND** the stream the zone switch started then stalls
- **THEN** the next `resolver.mpv.respawn` span's `attrs.consecutive` is one higher than the last span emitted, or 1 when none was

### Requirement: A stall episode survives the resolver's own stream swaps and ends at a user seek

A stream swap that the resolver makes on its own SHALL keep the open stall episode: its backoff step, its `consecutive` count and its 10-minute ceiling, measured from the episode's first stall. These swaps are the automatic shim → live swap near the snapshot edge and its end-of-stream retry. A flapping outage that crosses the shim ↔ master boundary SHALL therefore still back off and give up. A seek the user asks for through `/seek` ("back to live", a rewind, "restart the programme") SHALL end the open stall episode, as a fresh `/play` does, so the next stall starts a fresh backoff with `consecutive` back at 1 and a fresh 10-minute ceiling. A zone reroute is not a seek and SHALL keep the episode. A seek that swaps streams starts the fresh episode when it replaces mpv, whether or not it then answers `ok`. A `/seek` accepted while a backoff respawn is booked (or held by a pause) that does not swap streams reaches no playing stream, because the failed attempt's mpv is gone or at its end: it SHALL still start a fresh episode, and SHALL keep that respawn as the fresh episode's first attempt, run at once (at `/unpause` when held), so playback still recovers.

#### Scenario: The automatic swap back to live keeps the stall episode

- **WHEN** a stall episode is in progress on the shim URL after a rewind, with one or more respawns recorded
- **AND** the resolver swaps to BBC's master live URL on its own (the automatic swap near the snapshot edge, or its end-of-stream retry)
- **AND** the master stream then stalls
- **THEN** the next respawn continues the episode's `consecutive` count and waits the episode's next backoff step
- **AND** the give-up (`error` with `playback_stalled_repeatedly`) still comes 10 minutes after the episode's first stall, not 10 minutes after the swap

#### Scenario: A user seek starts a fresh stall episode

- **WHEN** a stall episode is in progress
- **AND** the user asks for "back to live" or a rewind, and the resolver accepts the `/seek`
- **AND** the stream stalls again afterwards
- **THEN** the watchdog respawns at once with `consecutive` 1
- **AND** the 10-minute ceiling is measured from this new stall

#### Scenario: A seek that reaches no stream leaves the booked respawn to recover

- **WHEN** a stall episode is in progress and a backoff respawn is booked because the respawned mpv exited or reached its end (`/state` reports `loading`, or `paused` when a `/pause` holds the respawn)
- **AND** the user seeks within the stream, and the resolver accepts the `/seek`
- **THEN** the booked respawn still runs, at once (at `/unpause` when held), and playback resumes
- **AND** its `resolver.mpv.respawn` span has `attrs.consecutive` 1, and the 10-minute ceiling is measured from the seek

### Requirement: A seek out of `error` starts a fresh stall episode

An `error` state SHALL NOT end the listening session: `/seek` SHALL still be accepted from `error`, and a seek that swaps streams SHALL respawn the same content. When a seek takes the session out of `error`, including after the 10-minute give-up (`playback_stalled_repeatedly`), the stall-episode ledger SHALL start fresh. A later stall SHALL then get the full backoff schedule and a fresh 10-minute ceiling, not an immediate give-up.

#### Scenario: Back to live after a give-up gets the full retry schedule again

- **WHEN** live-radio playback has given up after 10 minutes of stalls and `/state` reports `error` with `playback_stalled_repeatedly`
- **AND** the user asks for "back to live" or a rewind, and the seek respawns the station
- **AND** the stream later stalls again
- **THEN** the watchdog respawns with `consecutive` 1 rather than giving up at once
- **AND** later respawns follow the 5 s / 10 s / 20 s / 30 s backoff
- **AND** the next give-up comes only 10 minutes after this new first stall

#### Scenario: A rewind after a give-up starts fresh even when it fails

- **WHEN** `/state` reports `error` with `playback_stalled_repeatedly`
- **AND** the user asks for a rewind, and the resolver replaces the master stream with the shim, but the `/seek` then answers `ok: false` (the shim reports no duration) or the shim fails to spawn
- **THEN** a stall on the shim that did start gets `consecutive` 1 and the full backoff, not an immediate give-up
- **AND** a shim that fails to spawn leaves `/state` in `error` as a failed replacement, with no second `playback_stalled_repeatedly` give-up

## MODIFIED Requirements

### Requirement: Live-radio playback recovers from mid-stream stalls without user intervention

A live-radio session that has reached `state: "playing"` SHALL recover from a mid-stream playback stall (defined in the `playback` capability as `playback-time` failing to advance for `RADIOBOX_PLAYBACK_STALL_MS` while `pause` is `false`) without requiring a wake-word retry or any other user-issued voice command. The recovery SHALL produce at most a brief audible gap covering the kill-and-respawn time; the live-radio capability SHALL NOT silently terminate audio output for periods longer than that gap when the underlying CDN and VPN remain healthy.

#### Scenario: Stalled Radio 4 stream resumes audibly after watchdog respawn

- **WHEN** `radiobox play radio4` has reached `state: "playing"` and is producing audio
- **AND** mpv subsequently stalls (e.g. due to Akamai keep-alive closures accumulating CLOSE-WAIT sockets, as observed 2026-05-09)
- **AND** the underlying gluetun VPN tunnel and BBC CDN remain reachable
- **THEN** the resolver's playback watchdog respawns mpv on the same UK HLS manifest URL
- **AND** audio resumes from the live edge of the stream within seconds
- **AND** the user does NOT need to issue a wake-word command to recover

#### Scenario: Repeated stalls surface as a playback error rather than silence

- **WHEN** live-radio playback stalls and the watchdog has kept retrying for 10 minutes since the first stall of the episode without playback advancing
- **THEN** the resolver `/state` reports the `error` state with `error.message` containing `"playback_stalled_repeatedly"`
- **AND** the failure is observable to the orchestrator via the existing `/state` polling path (per the `playback` capability)
- **AND** the live-radio capability does NOT mask the failure as silent audio
- **AND** no spoken notice is given for the give-up

#### Scenario: A second stall shortly after a respawn is retried after a backoff, not surfaced as an error

- **WHEN** the watchdog has respawned mpv after a stall
- **AND** the respawned stream stalls again within 30 seconds (the network is still bad)
- **THEN** the watchdog respawns mpv again once the backoff since the previous respawn has elapsed, rather than transitioning to `error`
- **AND** while the stall persists, successive respawns are spaced at least 5 s, 10 s, 20 s, 30 s, then every 30 s after the previous respawn
- **AND** each respawn reuses the session's `ContentRef` (same URL and feed)

#### Scenario: Playing without any playback-time is a stall

- **WHEN** mpv has entered `playing` (initially or after a respawn) but reports no `playback-time` for 10 seconds
- **THEN** the watchdog treats it as a stall and it feeds the same backoff schedule
- **AND** `/state` does NOT report a silent `playing` indefinitely

#### Scenario: Retrying stops when the content is no longer wanted or playback recovers

- **WHEN** a stall episode is in progress
- **AND** playback advances again, or the user stops, or the user seeks (`/seek`), or a fresh `/play` replaces the content
- **THEN** the watchdog ends the episode: the next stall starts a fresh backoff with `consecutive` back at 1 and a fresh 10-minute ceiling
- **AND** a pending backoff respawn is cancelled and does not restart playback, except after a seek that reaches no stream, where it stays as the fresh episode's first attempt

#### Scenario: A pause suspends retrying without resetting the episode

- **WHEN** a stall episode is in progress
- **AND** the stream is paused (including the orchestrator's pause for the listen window on every wake)
- **THEN** the watchdog does not evaluate or respawn while paused
- **AND** the episode's `consecutive` count and 10-minute ceiling are kept, not reset

#### Scenario: A fast-failing respawn feeds the backoff instead of ending playback

- **WHEN** a stall episode is in progress (at least one watchdog respawn already happened for this content)
- **AND** the respawned mpv exits, reaches end of stream / idle, fails to reach `playing` within the spawn timeout, or the respawn itself fails
- **AND** the 10-minute ceiling has not been reached
- **THEN** the resolver does NOT transition to `error` (`playback_exited`, `playback_failed_to_start`, `playback_respawn_failed`) or `stopped`
- **AND** `/state` reports `loading` while the next respawn waits for its backoff step
- **AND** at the ceiling it ends in `error` with `playback_stalled_repeatedly`
- **AND** with no stall episode in progress (e.g. a fresh `/play` that fails) those outcomes behave exactly as before

#### Scenario: A fresh play of the same station resets the retry ledger

- **WHEN** a stall episode on a station has recorded one or more respawns
- **AND** the user issues a new `/play` of the same station
- **THEN** the watchdog's respawn ledger is reset, so a subsequent stall respawns immediately with `consecutive` 1
- **AND** a voice "resume" (a `/pause` followed by a fresh `/play`) resets it the same way
