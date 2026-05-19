## MODIFIED Requirements

### Requirement: Audio automatically unpauses after voice pipeline completes

The orchestrator SHALL track playback intent across user turns via an in-memory `PlaybackIntent` state with four states: `Idle` (no provider has played in this session), `Playing` (a provider is actively playing), `ListenDucked` (a `/listening/start` paused a previously-playing provider and a resume is owed at end-of-listen), and `UserStopped` (the user explicitly stopped or paused playback and no automatic resume is permitted until the user issues a new play / resume command).

Transitions are driven by:

- **`/listening/start` handling**: when the prior state is `Playing`, transitions to `ListenDucked` AND records the prior provider; when the prior state is `Idle` or `UserStopped`, the state is unchanged and the duck call is omitted or a no-op (Spotify pause on an already-paused session is still permitted but does not change orchestrator state).
- **Skill dispatch outcomes**: a successful `play_audio`, `play_live_radio`, `play_spotify`, or `playback_control` Resume transitions to `Playing` (and clears `UserStopped` if set); a successful `playback_control` Stop or Pause, or `stop_everything`, transitions to `UserStopped`.
- **End-of-listen** (defined below): when state is `ListenDucked`, resumes audio via the provider-appropriate API and transitions to `Playing`; for any other state, end-of-listen is a no-op.

End-of-listen is triggered exactly once per `/listening/start` by whichever of the following arrives first: (a) `/listen` completion (success or error path), (b) `/listening/cancel` from the satellite, or (c) the orchestrator's listen watchdog firing. The resume call SHALL branch on the *current* `current_provider` at end-of-listen time: when `Spotify`, resume via `PUT /v1/me/player/play` (no body); when `Bbc`, call the resolver's `/unpause` endpoint. Resume failures SHALL be logged at WARN and SHALL NOT change the `/listen` response.

The orchestrator SHALL NOT make resume decisions based on a per-skill `should_unpause_after` flag — resume policy is entirely determined by `PlaybackIntent` state at end-of-listen.

#### Scenario: Unpause after non-playback-control commands

- **WHEN** the voice pipeline resolves to a `Search`, `NowPlaying`, weather query, shopping-list add, or volume-change command
- **AND** `PlaybackIntent` was `ListenDucked` when `/listen` completed
- **THEN** the orchestrator runs end-of-listen and resumes via the provider-appropriate API
- **AND** transitions `PlaybackIntent` to `Playing`
- **AND** audio comes back from the paused position (or live edge, for stale HLS)

#### Scenario: No unpause after explicit Stop command

- **WHEN** the voice pipeline resolves to `PlaybackAction::Stop`
- **AND** `PlaybackIntent` was `ListenDucked` when the Stop dispatched
- **THEN** the Stop dispatch transitions `PlaybackIntent` to `UserStopped`
- **AND** end-of-listen sees `UserStopped` and does NOT resume
- **AND** playback remains stopped as the user intended

#### Scenario: No unpause after explicit Pause command

- **WHEN** the voice pipeline resolves to `PlaybackAction::Pause`
- **AND** `PlaybackIntent` was `ListenDucked` when the Pause dispatched
- **THEN** the Pause dispatch transitions `PlaybackIntent` to `UserStopped`
- **AND** end-of-listen does NOT issue an additional resume
- **AND** playback remains paused as the user intended

#### Scenario: No unpause after new Play command replaces content

- **WHEN** the voice pipeline resolves to a `LiveStation`, `Podcast`, `Programme`, `play_spotify`, or `PlaybackAction::Resume` command
- **AND** `PlaybackIntent` was `ListenDucked` when the play dispatched
- **THEN** the play dispatch transitions `PlaybackIntent` to `Playing`
- **AND** end-of-listen sees `Playing` and does NOT issue an additional resume
- **AND** the new playback starts via the normal `/play` path

#### Scenario: No unpause after user stopped, then asked a question

- **WHEN** the user says "Jarvis, stop" while audio is playing
- **AND** `PlaybackIntent` transitions to `UserStopped`
- **AND** on a subsequent turn the user says "what's the weather"
- **AND** `/listening/start` sees `PlaybackIntent == UserStopped` and does NOT pause (or pauses an already-paused Spotify session as a no-op)
- **AND** the weather skill returns its forecast
- **THEN** end-of-listen sees `UserStopped` and does NOT resume
- **AND** the audio that was stopped remains stopped after the weather response plays

#### Scenario: No unpause after user stopped, then misroute or transient error

- **WHEN** the user says "Jarvis, stop" while audio is playing
- **AND** `PlaybackIntent` transitions to `UserStopped`
- **AND** on a subsequent turn the `/listen` pipeline returns an error (misroute, transient skill failure, ASR rejection)
- **THEN** the error-finalization path invokes end-of-listen
- **AND** end-of-listen sees `UserStopped` and does NOT resume
- **AND** the audio that was stopped remains stopped

#### Scenario: Resume failure does not change /listen response

- **WHEN** end-of-listen attempts the resume
- **AND** the resolver or Spotify Web API is unreachable or returns an error
- **THEN** the orchestrator logs a warning at WARN level
- **AND** the `/listen` response is unchanged (status, body, and `ok: true` flag are as they would be without the resume attempt)
- **AND** audio remains paused (user-recoverable via a subsequent voice command)

#### Scenario: Implicit resume resumes Spotify when provider is Spotify

- **WHEN** the voice pipeline resolves to a non-disruptive command (now_playing, weather, shopping add, …)
- **AND** `current_provider == Spotify` at end-of-listen
- **AND** `PlaybackIntent` was `ListenDucked`
- **THEN** the orchestrator calls `PUT /v1/me/player/play` on the Spotify Web API (no body — resume the existing context)
- **AND** the orchestrator does NOT call the resolver's `/unpause` endpoint
- **AND** the Spotify Connect stream resumes from the paused position
- **AND** `PlaybackIntent` transitions to `Playing`

## ADDED Requirements

### Requirement: Orchestrator ends the listen window on satellite cancel

The orchestrator SHALL expose `POST /listening/cancel` for the satellite to signal that a wake-driven listen window has ended without dispatching a `/listen`. The endpoint SHALL accept an empty body OR an optional `{ "token": <u64> }` field naming the listen window being cancelled. The endpoint SHALL return HTTP 200 with an empty JSON object on success. The endpoint SHALL be idempotent: a cancel for a listen window that has already ended (via `/listen`, an earlier `/listening/cancel`, or watchdog) SHALL succeed silently as a no-op.

On receipt, the orchestrator SHALL invoke end-of-listen exactly once per listen window. Repeated cancels for the same window SHALL NOT trigger duplicate end-of-listen invocations.

#### Scenario: Cancel after no-speech bail releases the duck

- **WHEN** the user says only the wake phrase ("hey jarvis")
- **AND** the satellite's first-window VAD bails on no-speech without dispatching `/listen`
- **AND** `PlaybackIntent` is `ListenDucked` (audio was playing at wake-detect time)
- **THEN** the satellite POSTs `/listening/cancel` to the orchestrator
- **AND** the orchestrator invokes end-of-listen
- **AND** end-of-listen resumes audio via the provider-appropriate API
- **AND** `PlaybackIntent` transitions to `Playing`

#### Scenario: Cancel when nothing was ducked is a no-op

- **WHEN** the satellite POSTs `/listening/cancel`
- **AND** `PlaybackIntent` is `Idle` or `UserStopped`
- **THEN** the orchestrator returns HTTP 200 with no resume call
- **AND** `PlaybackIntent` is unchanged

#### Scenario: Duplicate cancel for the same listen window is idempotent

- **WHEN** the satellite POSTs `/listening/cancel` for a listen window
- **AND** the orchestrator has already ended that window (via an earlier cancel, the watchdog, or a completed `/listen`)
- **THEN** the orchestrator returns HTTP 200
- **AND** does NOT trigger a second end-of-listen
- **AND** does NOT issue a duplicate resume call

### Requirement: Listen watchdog backstops missing cancel and listen

The orchestrator SHALL arm a per-listen-window watchdog timer when handling `/listening/start`. The watchdog SHALL be cancelled when either `/listen` completes for that window OR `/listening/cancel` arrives for that window. If neither happens within a configurable duration (`RADIOBOX_LISTEN_WATCHDOG_MS`, default **20000** ms), the watchdog SHALL fire and invoke end-of-listen for the abandoned window. The orchestrator SHALL log a WARN diagnostic when the watchdog fires (`listen_watchdog_fired token=<value>`), so abandoned listens are visible in activations and logs.

The watchdog SHALL be keyed by a per-window monotonic token (`listen_token`) so that a stale watchdog from a prior listen window cannot end a fresh window. The token SHALL be returned to the satellite in the `/listening/start` response and SHALL be echoed back in optional `token` fields on `/listen` and `/listening/cancel` requests. When the satellite omits the token (backwards compatibility with older builds), the orchestrator SHALL treat the cancel or listen as referring to the current window.

#### Scenario: Watchdog fires when satellite never POSTs /listen or /listening/cancel

- **WHEN** the orchestrator handles `/listening/start` and `PlaybackIntent` transitions to `ListenDucked`
- **AND** neither `/listen` nor `/listening/cancel` arrives for at least `RADIOBOX_LISTEN_WATCHDOG_MS`
- **THEN** the watchdog fires
- **AND** the orchestrator invokes end-of-listen for the abandoned window
- **AND** end-of-listen resumes audio via the provider-appropriate API
- **AND** `PlaybackIntent` transitions to `Playing`
- **AND** the orchestrator logs `listen_watchdog_fired` at WARN

#### Scenario: Watchdog is cancelled by /listen completion

- **WHEN** the orchestrator handles `/listening/start` and arms the watchdog
- **AND** `/listen` arrives within the watchdog window
- **AND** `/listen` completes (success or error)
- **THEN** the watchdog is cancelled
- **AND** the watchdog does NOT fire later
- **AND** end-of-listen runs exactly once via the `/listen` path

#### Scenario: Watchdog is cancelled by /listening/cancel

- **WHEN** the orchestrator handles `/listening/start` and arms the watchdog
- **AND** `/listening/cancel` arrives within the watchdog window
- **THEN** the watchdog is cancelled
- **AND** the watchdog does NOT fire later
- **AND** end-of-listen runs exactly once via the cancel path

#### Scenario: Stale watchdog token does not end a fresh listen window

- **WHEN** the watchdog timer for listen window `N` fires after the orchestrator has already handled `/listening/cancel` for window `N` and a subsequent `/listening/start` minted window `N+1`
- **THEN** the firing watchdog observes that the current token is `N+1`, not `N`
- **AND** the watchdog does NOT invoke end-of-listen
- **AND** the watchdog logs a `listen_watchdog_stale` diagnostic at DEBUG and exits
