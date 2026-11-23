# live-radio spec delta: back to live after a pause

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
- **AND** playback advances again, or the user stops, or the content changes
- **THEN** the watchdog ends the episode: the next stall starts a fresh backoff with `consecutive` back at 1 and a fresh 10-minute ceiling
- **AND** a pending backoff respawn is cancelled and does not restart playback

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
- **AND** a voice "resume" that rejoins the live edge with a fresh `/play` (the session was not `paused`, or it was held paused with a booked respawn, whose unpause answers `loading`) resets it the same way
- **AND** a voice "resume" that unpauses a paused stream in place does NOT reset it (see "A pause suspends retrying without resetting the episode")

### Requirement: Live-radio playback supports returning to the live edge

A live-radio session that has been rewound (i.e. mpv is currently on the shim URL) SHALL support a "back to live" action that swaps mpv from the shim URL back to BBC's master live HLS URL, putting the user at the current wall-clock live edge — i.e. what is broadcasting right now. The orchestrator SHALL cover the brief mpv kill-and-respawn gap with a Piper TTS confirmation ("returning to live").

A live-radio session on the master live URL that a pause has left behind live SHALL support the same action. A session resumed after a pause plays from mpv's buffer, the length of the pause behind live (see `provider-named-resume`). The resolver SHALL count the time the current mpv has spent paused (reset on every spawn; a paused spawn counts from its spawn). When that is 20 seconds or more, "back to live" SHALL kill mpv and restart it on the same master URL (keeping the session's feed, UK or WW), answer `swapped: true`, and keep a paused session paused. Shorter totals are wake listen windows and SHALL NOT count as behind.

When mpv is on the master live URL at the live edge (the user was never rewound or paused for 20 seconds or more, or has already returned to live), "back to live" SHALL be a no-op success — the response confirms the user is already at live, and no respawn is performed.

#### Scenario: Back to live from a rewound position
- **WHEN** the user has rewound to the start of a programme that began 30 minutes ago (mpv on the shim URL)
- **AND** has listened for 5 minutes (so playback is 25 minutes behind wall-clock live)
- **AND** then issues "back to live"
- **THEN** the orchestrator speaks "returning to live" via Piper TTS
- **AND** in parallel the resolver kills mpv and restarts it on BBC's master live URL
- **AND** the user hears the TTS confirmation followed by current live audio with no perceptible silence gap

#### Scenario: Back to live after resuming from a pause
- **WHEN** the user paused live Radio 4 for 60 seconds and then resumed it (mpv on the master live URL, 60 seconds behind live)
- **AND** then issues "back to live"
- **THEN** the resolver kills mpv and restarts it on the same master live URL
- **AND** the resolver answers `swapped: true`
- **AND** the user hears current live audio
- **AND** a second "back to live" straight after is a no-op

#### Scenario: Back to live when already at the live edge on the master live URL is a no-op
- **WHEN** mpv is currently on BBC's master live URL (user has not rewound or paused beyond wake listen windows, or returned to live already)
- **AND** the user issues "back to live"
- **THEN** the resolver does NOT kill or respawn mpv
- **AND** the resolver returns success with a no-op indication
- **AND** the orchestrator speaks a short confirmation (e.g. "you're already live") OR omits the TTS — implementation choice

#### Scenario: Back to live with nothing playing returns refusal
- **WHEN** the resolver state is `idle` (no live-radio session active)
- **AND** the user issues "back to live"
- **THEN** the orchestrator returns a graceful-refusal envelope ("nothing's playing", status `nothing_playing`) per the `skill-routing` capability
- **AND** the resolver is not asked to swap or respawn anything
