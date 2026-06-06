## MODIFIED Requirements

### Requirement: Orchestrator tracks `current_provider` and switches on successful dispatch

The orchestrator SHALL hold a single `current_provider` value of type `Provider { Bbc, Spotify }` in shared application state. Its initial value at boot SHALL be `Provider::Bbc`. It SHALL be written by the success path of a content-provider skill's dispatch — Spotify's `play_spotify` tool success sets it to `Spotify`; any BBC dispatch success (live-station claim, scoped BBC dispatch) sets it to `Bbc`. It SHALL ALSO be written by a successful **provider-named resume** (`playback_control` resume that names a provider, e.g. "resume the BBC", "resume Spotify") — that action sets `current_provider` to the named provider (see the `provider-named-resume` capability). The value SHALL NOT be persisted to disk; a container restart returns to the default. The value SHALL NOT be written by bare `playback_control` stop, pause, or unnamed resume — stopping or resuming the *current* provider does not switch the system to the other.

The value SHALL be readable by `playback_control` and `now_playing` for backend routing, and SHALL be recorded on every activations-buffer entry alongside `route_path` for observability.

#### Scenario: Successful Spotify dispatch sets current_provider

- **WHEN** `SpotifySkill::dispatch` calls `play_spotify(query="jazz")` and the Spotify Web API responds 204
- **THEN** `current_provider` is set to `Provider::Spotify`
- **AND** the activations-buffer entry for this turn records `current_provider = spotify`

#### Scenario: Successful BBC dispatch sets current_provider

- **WHEN** a BBC live-station claim succeeds (e.g. "play Radio 4" → mpv playback starts)
- **THEN** `current_provider` is set to `Provider::Bbc`
- **WHEN** a scoped BBC dispatch succeeds (e.g. "play More or Less" → resolver `/play` returns success)
- **THEN** `current_provider` is set to `Provider::Bbc`

#### Scenario: Provider-named resume switches the provider

- **WHEN** `current_provider == Spotify`
- **AND** the user utters "resume the BBC" and the resume succeeds
- **THEN** `current_provider` is set to `Provider::Bbc`

#### Scenario: Stop does not switch the provider

- **WHEN** `current_provider == Spotify`
- **AND** the user utters "stop"
- **THEN** `playback_control` issues the Spotify pause API call
- **AND** `current_provider` remains `Provider::Spotify` after the stop completes
- **AND** the next "stop" while idle is a no-op pause against Spotify (tolerable)

#### Scenario: Bare resume does not switch the provider

- **WHEN** `current_provider == Spotify`
- **AND** the user utters the bare verb "resume"
- **THEN** `playback_control` resumes Spotify
- **AND** `current_provider` remains `Provider::Spotify`

#### Scenario: Container restart returns to BBC default

- **WHEN** the orchestrator container is restarted
- **THEN** `current_provider` initialises to `Provider::Bbc`
- **AND** the first stop/pause/resume after restart routes to the BBC backend (a no-op if no BBC playback is active)
