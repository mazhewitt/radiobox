## ADDED Requirements

### Requirement: Resolver exposes a playback API as the canonical orchestrator-facing surface

The resolver SHALL expose `POST /play`, `POST /pause`, `POST /stop`, and `GET /state` as the canonical orchestrator-facing entry points for content playback. `POST /play` SHALL accept the same `content_ref` body shape as the legacy `/resolve` endpoint (`{ "kind": "live_radio"|"podcast"|"on_demand", "name": string }`), resolve the request internally using the existing tier-ordering rules, and start audio playback by spawning mpv as a child process of the resolver. The orchestrator SHALL NOT call `/resolve` on the playback path; the URL never crosses the orchestrator/resolver boundary on the canonical flow.

#### Scenario: POST /play resolves and starts playback for a live-radio request

- **WHEN** the orchestrator sends `POST /play` with body `{ "kind": "live_radio", "name": "radio4" }`
- **AND** Gluetun reports `GB`
- **THEN** the resolver runs the same Tier 2/3 fallback chain `/resolve` would run for the same input
- **AND** spawns mpv with the resolved stream URL and the resolver's BBC cookie jar (when applicable)
- **AND** waits for mpv to report `idle-active=false` (playback started)
- **AND** returns HTTP 200 with body matching `{ "state": "playing", "title": <string>, "tier": "tier2", "started_at": <iso8601> }`
- **AND** the response does NOT contain a `stream_url` field

#### Scenario: POST /play for a BBC Sounds exclusive uses the in-process cookie jar

- **WHEN** the resolver has a populated `bbc-storage-state.json` and the orchestrator sends `POST /play` with `{ "kind": "on_demand", "name": "<an exclusive programme>" }`
- **THEN** the resolver's MediaSelector call uses the in-process cookies
- **AND** mpv is spawned with `--http-header-fields=Cookie: <jar>` so HLS playlist refreshes and segment fetches authenticate
- **AND** the response is HTTP 200 with `state: "playing"` and `tier: "tier3"`
- **AND** no cookie material crosses the orchestrator/resolver boundary

#### Scenario: POST /pause and POST /stop drive the running mpv

- **WHEN** mpv is currently playing
- **AND** the orchestrator sends `POST /pause`
- **THEN** the resolver sends a `pause` command over mpv's JSON IPC socket
- **AND** the response is HTTP 200 with body `{ "state": "paused", ... }`
- **AND** a subsequent `GET /state` reports `state: "paused"`
- **WHEN** the orchestrator subsequently sends `POST /stop`
- **THEN** mpv exits, the resolver clears its child-process state
- **AND** the response is HTTP 200 with body `{ "state": "stopped", ... }`
- **AND** a subsequent `GET /state` reports `state: "idle"`

#### Scenario: GET /state reflects mpv state via JSON IPC observers

- **WHEN** an mpv child is running
- **AND** the orchestrator sends `GET /state`
- **THEN** the response is HTTP 200 with a body matching `{ "state": "playing"|"paused"|"stopped"|"loading"|"error"|"idle", "title"?: string, "position_s"?: number, "duration_s"?: number, "source"?: "tier1"|"tier2"|"tier3", "started_at"?: <iso8601> }`
- **AND** for live radio, `duration_s` is null (no fixed duration)
- **AND** the values are derived from mpv property observers (`pause`, `idle-active`, `playback-time`, `duration`, `media-title`), not log scraping

#### Scenario: /play, /pause, /stop, /state do not return stream URLs

- **WHEN** the orchestrator calls any of the playback endpoints
- **THEN** no response body field contains a stream URL
- **AND** no log line emitted by the resolver for these endpoints includes a stream URL at INFO or above

### Requirement: Resolver replaces a running mpv child on a fresh /play call

The resolver SHALL maintain at most one mpv child at any time. When `POST /play` is called and a prior mpv child is still alive, the resolver SHALL kill it (SIGTERM, then SIGKILL after a 2-second grace) before spawning a new one. The user-visible state during the transition SHALL be `loading`.

#### Scenario: Switching from radio4 to radio6music kills the prior mpv

- **WHEN** mpv is currently playing radio4 and the orchestrator sends `POST /play { "kind": "live_radio", "name": "radio6music" }`
- **THEN** the prior mpv child receives SIGTERM
- **AND** the resolver waits up to 2 seconds for clean exit, then SIGKILL if needed
- **AND** a new mpv child is spawned for radio6music
- **AND** during the transition, `GET /state` may report `loading`
- **AND** after the new mpv reports `idle-active=false`, `GET /state` reports `playing` with the new title

#### Scenario: Only one mpv process exists at any moment

- **WHEN** an operator runs `pgrep -c mpv` inside the resolver container at any point during normal operation
- **THEN** the count is 0 or 1 (never higher)

### Requirement: Resolver detects mpv start failures and stalls

The resolver SHALL enforce two timeouts on the running mpv child: a *spawn-to-playing* timeout of 15 seconds (mpv must report `idle-active=false` within this window) and a *stalled-stream* timeout of 30 seconds (`playback-time` must advance while the state is `playing`). On either timeout, the resolver SHALL kill mpv and transition state to `error` with a typed error kind (`playback_failed_to_start` or `playback_stalled`).

#### Scenario: mpv that never starts playing is killed

- **WHEN** an mpv child is spawned for a stream URL that mpv cannot fetch (e.g. 403 with no session)
- **AND** 15 seconds elapse without mpv reporting `idle-active=false`
- **THEN** the resolver kills mpv
- **AND** `GET /state` reports `{ "state": "error", "reason": "playback_failed_to_start", "message": "..." }`

#### Scenario: A stalled stream is killed and surfaced as error

- **WHEN** mpv is in state `playing` and the observed `playback-time` does not advance for 30 seconds
- **THEN** the resolver kills mpv
- **AND** `GET /state` reports `{ "state": "error", "reason": "playback_stalled", "message": "..." }`

#### Scenario: Unexpected mpv exit transitions state to error

- **WHEN** mpv exits non-zero (or with a non-zero signal) while the resolver expects it to be playing
- **THEN** the resolver's SIGCHLD handler captures the exit code
- **AND** `GET /state` reports `{ "state": "error", "reason": "playback_exited", "message": "mpv exited with code <n>" }`

### Requirement: Resolver applies an audio-output env knob to mpv

The resolver SHALL read `RADIOBOX_AUDIO_OUT` (default `alsa`) from its environment and pass its value as `--ao=<value>` to every spawned mpv. Valid values for this slice are `alsa` and `null`. The provisioner SHALL set this value per environment (Pi: `alsa`; dev VM: per the slice-7 spike outcome).

#### Scenario: Dev VM uses --ao=null when configured

- **WHEN** `RADIOBOX_AUDIO_OUT=null` is set in `/etc/radiobox/resolver.env` on the dev VM
- **AND** the orchestrator sends `POST /play`
- **THEN** the resolver spawns `mpv --ao=null …`
- **AND** mpv reports `idle-active=false` even with no audio hardware available
- **AND** `GET /state` reports `state: "playing"`
- **AND** no audio is produced

#### Scenario: Pi uses --ao=alsa for real audio output

- **WHEN** `RADIOBOX_AUDIO_OUT=alsa` is set on a Pi (slice 10) with a working ALSA device
- **AND** the orchestrator sends `POST /play`
- **THEN** the resolver spawns `mpv --ao=alsa …`
- **AND** audio plays through the device

#### Scenario: Unknown audio-out value fails fast at startup

- **WHEN** the resolver starts with `RADIOBOX_AUDIO_OUT=pulse` (a value not in the supported list for this slice)
- **THEN** the resolver process exits non-zero before binding its HTTP listener
- **AND** the error message names the supported values (`alsa`, `null`)

## MODIFIED Requirements

### Requirement: Resolver `/resolve` is a debug-only side door

The resolver SHALL retain `POST /resolve` accepting the same `content_ref` body and returning a `Resolved` body with `stream_url`. The endpoint SHALL be documented as a debug-only side door — useful for resolver-side tests and ad-hoc diagnostics — and SHALL NOT be called by the orchestrator on the canonical playback path. The orchestrator MAY continue to call `/resolve` from contract tests that need to assert URL shape, but SHALL NOT depend on `/resolve` for end-user playback. No stability guarantees are made for the response envelope of `/resolve`.

#### Scenario: /resolve still returns a URL when called directly

- **WHEN** an operator runs `curl -X POST http://127.0.0.1:3000/resolve -d '{"kind":"live_radio","name":"radio4"}'` from the guest's root netns
- **THEN** the response is HTTP 200 with a body containing `tier`, `title`, and `stream_url`
- **AND** the URL is byte-identical to what slice 6 produced for the same input (debug parity)

#### Scenario: Orchestrator does not call /resolve on the playback path

- **WHEN** an operator runs `git grep -n '/resolve' crates/radiobox-orchestrator/src/`
- **THEN** matches only appear in test files, comments, or debug-only code paths
- **AND** the orchestrator's MCP `play_*` handlers do not call `/resolve`

#### Scenario: /resolve does not appear in the orchestrator's MCP envelope

- **WHEN** any MCP tool returns its envelope to a caller
- **THEN** the envelope does not contain a `stream_url` field at any nesting level
- **AND** the envelope does not reference `/resolve` in any string field

### Requirement: `/resolve` slice-7 demotion is now in effect

The resolver's `/resolve` endpoint, which slice 6 documented as transitional, SHALL be demoted by slice 7 to a debug-only side door. The canonical playback contract SHALL be `POST /play { content_ref }`. The slice-6 statement that "this slice's `/resolve` returning a stream URL is a transitional contract" is now fulfilled.

#### Scenario: Spec text reflects the slice-7 fulfilment

- **WHEN** a developer reads `openspec/specs/content-resolution-service/spec.md` after slice 7 archives
- **THEN** the spec describes `/play`/`/pause`/`/stop`/`/state` as the canonical surface
- **AND** the spec describes `/resolve` as a debug-only side door retained for diagnostics
- **AND** there is no remaining reference to `/resolve` as the orchestrator's happy-path endpoint
