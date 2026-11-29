## MODIFIED Requirements

### Requirement: Audio automatically unpauses after voice pipeline completes

The orchestrator SHALL track playback intent across user turns via an in-memory `PlaybackIntent` state with four states: `Idle` (no provider has played in this session), `Playing` (a provider is actively playing), `ListenDucked` (a `/listening/start` paused a previously-playing provider and a resume is owed at end-of-listen), and `UserStopped` (the user explicitly stopped or paused playback and no automatic resume is permitted until the user issues a new play / resume command).

Transitions are driven by:

- **`/listening/start` handling**: when the prior state is `Playing`, transitions to `ListenDucked` AND records the prior provider; when the prior state is `Idle` or `UserStopped`, the state is unchanged and the duck call is omitted or a no-op (Spotify pause on an already-paused session is still permitted but does not change orchestrator state).
- **Skill dispatch outcomes**: a successful `play_audio`, `play_live_radio`, `play_spotify`, or `playback_control` Resume transitions to `Playing` (and clears `UserStopped` if set); a successful voice `playback_control` Next or Previous on Spotify resumes Spotify via `PUT /v1/me/player/play` (no body) and transitions to `Playing` (clearing `ListenDucked` or `UserStopped`), unless a newer wake has superseded the turn, in which case it changes nothing and the newer wake's window owes the resume; a successful `playback_control` Stop or Pause, or `stop_everything`, transitions to `UserStopped`.
- **End-of-listen** (defined below): when state is `ListenDucked`, resumes audio via the provider-appropriate API and transitions to `Playing`; for any other state, end-of-listen is a no-op.

End-of-listen is triggered exactly once per `/listening/start` by whichever of the following arrives first: (a) `/listen` completion (success or error path), (b) `/listening/cancel` from the satellite, or (c) the orchestrator's listen watchdog firing. The listen watchdog fires only after `RADIOBOX_LISTEN_WATCHDOG_MS` with **no sign of life**: a `/listen` turn under the same listen token that is still resolving, or a live follow-up window opened under that token, defers the watchdog until that turn resolves or that window's deadline passes (plus a short grace so the satellite's own `/listening/cancel` normally lands first) — the watchdog measures abandonment from the last sign of life, not from `/listening/start`, so a slow turn's own LLM and TTS time is never counted against the follow-up window it opens. The resume SHALL cover exactly the sources the window's wake pause was issued to: Spotify via `PUT /v1/me/player/play` (no body), BBC via the resolver's `/unpause` endpoint, both concurrently when the wake paused both, and neither when it paused neither. A superseding wake that inherits the owed resume also inherits what the earlier wake paused. When no record exists (the window ended before `/listening/start` recorded it, or the content plays in the living room and was not paused), the resume branches on the current `current_provider`: when `Spotify`, resume via `PUT /v1/me/player/play`; when `Bbc`, call the resolver's `/unpause`. Resume failures SHALL be logged at WARN and SHALL NOT change the `/listen` response.

The orchestrator SHALL NOT make resume decisions based on a per-skill `should_unpause_after` flag — resume policy is entirely determined by `PlaybackIntent` state at end-of-listen.

#### Scenario: Unpause after non-playback-control commands

- **WHEN** the voice pipeline resolves to a `NowPlaying`, weather query, shopping-list add, or volume-change command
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
- **AND** `/listening/start` sends its usual pause, which changes nothing because nothing is playing (the resolver's `/pause` for BBC, the Web API pause for Spotify), and leaves `PlaybackIntent` at `UserStopped`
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
