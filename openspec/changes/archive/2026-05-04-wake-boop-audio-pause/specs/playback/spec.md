## ADDED Requirements

### Requirement: Resolver supports POST /unpause to unpause playback

The resolver SHALL expose a `POST /unpause` endpoint that unpauses the current mpv playback via IPC (`set_property pause false`). The endpoint SHALL return a JSON envelope matching the shape of the existing `/pause` response (`{state, title?, source?, tier?, position_s?, duration_s?}`).

The endpoint name is deliberately `/unpause` (not `/resume`) to avoid colliding with the semantically different `playback_control/resume` MCP action, which re-resolves content via `resolve::play`. `/unpause` is a pure mpv IPC unpause — no resolution, no new playback session.

#### Scenario: Unpause unpauses paused playback

- **WHEN** mpv is paused (playback state is `paused`)
- **AND** the orchestrator POSTs to the resolver's `/unpause`
- **THEN** the resolver sends `set_property pause false` via mpv IPC
- **AND** waits up to 200 ms for the property-change event to arrive
- **AND** returns HTTP 200 with `{state: "playing", title: "<current title>", ...}`

#### Scenario: Unpause is a no-op when nothing is playing

- **WHEN** no mpv process is active (playback state is `idle`)
- **AND** the orchestrator POSTs to the resolver's `/unpause`
- **THEN** the resolver returns HTTP 200 with `{state: "idle"}`
- **AND** does not throw an error
- **AND** does not attempt to send an IPC command

#### Scenario: Unpause is a no-op when already playing

- **WHEN** mpv is already playing (playback state is `playing`)
- **AND** the orchestrator POSTs to the resolver's `/unpause`
- **THEN** the resolver returns HTTP 200 with `{state: "playing", title: "<current title>"}`
- **AND** does not throw an error
- **AND** does not send a redundant IPC command

#### Scenario: Live radio unpause after a long pause may skip to live edge

- **WHEN** an HLS live-radio stream has been paused longer than the playlist's segment retention window (typically 6–18 s for BBC streams)
- **AND** the orchestrator POSTs to the resolver's `/unpause`
- **THEN** the resolver sends the unpause IPC command
- **AND** mpv resumes from the closest available segment, which may be the live edge rather than the paused position
- **AND** the resolver returns HTTP 200 with the resulting `{state, title, ...}` envelope rather than treating segment loss as an error

### Requirement: Orchestrator exposes POST /listening/start for external pause orchestration

The orchestrator SHALL expose a `POST /listening/start` endpoint that the satellite calls before opening its capture window. The endpoint SHALL delegate to the resolver's `/pause` and return `{paused: true}` if audio was paused, or `{paused: false}` if no audio was playing (no-op). This endpoint SHALL NOT require a request body and SHALL respond within the orchestrator's standard resolver-call timeout.

#### Scenario: /listening/start pauses active playback

- **WHEN** the resolver is playing audio
- **AND** the satellite POSTs to the orchestrator's `/listening/start`
- **THEN** the orchestrator calls `resolve::pause()` which POSTs to the resolver's `/pause`
- **AND** returns HTTP 200 with `{ok: true, paused: true, state: "paused", ...}` echoing the resolver's envelope

#### Scenario: /listening/start returns paused false when nothing is playing

- **WHEN** the resolver has no active playback (state is `idle`)
- **AND** the satellite POSTs to the orchestrator's `/listening/start`
- **THEN** the orchestrator calls `resolve::pause()` which is a no-op on the resolver
- **AND** returns HTTP 200 with `{ok: true, paused: false, state: "idle"}`

#### Scenario: /listening/start handles resolver unreachable gracefully

- **WHEN** the resolver is unreachable
- **AND** the satellite POSTs to the orchestrator's `/listening/start`
- **THEN** the orchestrator returns HTTP 503 with an error envelope `{ok: false, error: {kind: "resolver_unreachable", ...}}`
- **AND** the satellite is expected to log the failure and proceed with capture (see `audio-duck-on-wake` capability for the satellite-side scenario)

### Requirement: Orchestrator implicitly unpauses after voice pipeline completes

The orchestrator's `POST /listen` handler SHALL call `resolve::unpause()` at the tail of the request, after `execute_voice_resolved_command` (and any TTS `speak` call inside it) has returned, UNLESS the resolved command falls into the no-unpause guard set.

The no-unpause guard set is:
- `Playback(Stop)` — user explicitly killed playback
- `Playback(Pause)` — user explicitly held playback
- `Playback(Resume)` — re-resolves and re-plays via `resolve::play`; old paused mpv is replaced
- `LiveStation(_)`, `Podcast(_)`, `Programme(_)` — a new mpv process is started by the play path; old paused mpv is replaced

All other resolved commands (`Search`, `NowPlaying`, `Playback(VolumeUp/VolumeDown/Next/Previous)`) SHALL trigger the implicit unpause.

#### Scenario: Implicit unpause runs after Search command

- **WHEN** the satellite POSTs to `/listen` with audio that resolves to `Search("documentaries about space")`
- **AND** `/listening/start` was called earlier (audio was paused)
- **THEN** the orchestrator runs the search and any TTS readback
- **AND** calls `resolve::unpause()` at the tail of `post_listen`
- **AND** the `/listen` response is returned to the satellite

#### Scenario: Implicit unpause is skipped after Stop command

- **WHEN** the satellite POSTs to `/listen` with audio that resolves to `Playback(Stop)`
- **AND** `/listening/start` was called earlier
- **THEN** the orchestrator executes the stop via `resolve::stop()`
- **AND** does NOT call `resolve::unpause()`
- **AND** playback remains stopped

#### Scenario: Implicit unpause is skipped after a new Play command

- **WHEN** the satellite POSTs to `/listen` with audio that resolves to `LiveStation("bbc_radio_fourfm")`
- **AND** `/listening/start` was called earlier
- **THEN** the orchestrator executes the play via `resolve::play()`
- **AND** does NOT call `resolve::unpause()`
- **AND** the new playback starts via the normal `/play` path

#### Scenario: Implicit unpause failure is logged and swallowed

- **WHEN** the orchestrator calls `resolve::unpause()` at the tail of `post_listen`
- **AND** the resolver is unreachable or returns a non-2xx response
- **THEN** the orchestrator logs a warning at WARN level including the resolver error
- **AND** does NOT change the `/listen` response shape or status
- **AND** the `/listen` response still returns the resolved-command result with `ok: true`
- **AND** audio remains in its paused state (user-recoverable via a subsequent voice command)
