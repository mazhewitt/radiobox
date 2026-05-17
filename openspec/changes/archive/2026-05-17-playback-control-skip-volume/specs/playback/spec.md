## MODIFIED Requirements

### Requirement: playback_control routes by current_provider

The orchestrator's `playback_control` handler SHALL branch on `current_provider` for every action. When `Spotify`:

- `pause` and `stop` SHALL call `PUT /v1/me/player/pause` on the named librespot device via the Spotify Web API client.
- `resume` SHALL call `PUT /v1/me/player/play` (with no body) to resume the same context.
- `next` SHALL call `POST /v1/me/player/next` on the named librespot device.
- `previous` SHALL call `POST /v1/me/player/previous` on the named librespot device.
- `restart` SHALL call `PUT /v1/me/player/seek?position_ms=0` on the named librespot device, restarting the currently playing track at position 0.

When `Bbc`:

- `pause`, `resume`, `stop` retain today's resolver-delegated behaviour (covered by the existing modified requirement).
- `next` and `previous` SHALL NOT call the resolver or any external service. The orchestrator SHALL return the graceful-refusal envelope described in the "BBC next/previous returns a graceful refusal" requirement below.
- `restart` SHALL inspect resolver state via `GET /state`. When the playing item is on-demand (finite duration: podcast, episode), the orchestrator SHALL POST `{ "position_s": 0 }` to the resolver's `POST /seek` endpoint. When the playing item is live radio, the orchestrator SHALL perform a schedule-aware rewind: query the BBC schedule for the active station, compute the seconds since the current programme started, and POST `{ "position_s": <delta_s>, "mode": "relative_back_from_live" }` to the resolver's `/seek` endpoint. When the playing item is live radio AND the schedule lookup fails OR the resolver reports `seek_out_of_buffer`, the orchestrator SHALL return the graceful-refusal envelope described in the "BBC live restart routing" requirement below. When nothing is playing, the orchestrator SHALL return a graceful-refusal envelope (spoken: "nothing's playing to restart").

For **both** providers, `volume_up` and `volume_down` SHALL POST `{ "delta_percent": +10 }` (or `-10`) to the resolver's `POST /volume/host` endpoint, which adjusts the host ALSA `Master` mixer on the Pi. The orchestrator SHALL NOT branch on `current_provider` for volume actions and SHALL NOT call the Spotify Web API volume endpoints. Per-source perceptual loudness is calibrated via pinned baselines in deployment config (see design D9): librespot's `--initial-volume` is pinned at 100 on the Pi to bring Spotify music into the same loudness band as BBC, mpv keeps its default volume of 100, Piper and canned acks use native amplitude.

Spotify has no separate "stop" semantics distinct from "pause"; for the Spotify branch, both `action: "stop"` and `action: "pause"` SHALL map to `PUT /v1/me/player/pause`.

#### Scenario: Pause while current provider is Spotify hits Spotify Web API

- **WHEN** `current_provider == Spotify`
- **AND** an MCP client POSTs `{ "action": "pause" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator does NOT call the resolver `/pause`
- **AND** the orchestrator calls `PUT /v1/me/player/pause` on the named "Radiobox" device
- **AND** the response envelope reports the Spotify Web API outcome

#### Scenario: Stop while current provider is Spotify maps to pause

- **WHEN** `current_provider == Spotify`
- **AND** an MCP client POSTs `{ "action": "stop" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator calls `PUT /v1/me/player/pause` (NOT an `mpv stop` against the resolver)
- **AND** the envelope reports the pause outcome
- **AND** `current_provider` remains `Provider::Spotify`

#### Scenario: Resume while current provider is Spotify hits Spotify Web API

- **WHEN** `current_provider == Spotify`
- **AND** an MCP client POSTs `{ "action": "resume" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator calls `PUT /v1/me/player/play` with no body (resume the existing context)

#### Scenario: Spotify Connect device disappears during pause

- **WHEN** `current_provider == Spotify`
- **AND** the named librespot device is not listed in `GET /v1/me/player/devices`
- **AND** an MCP client POSTs `{ "action": "pause" }`
- **THEN** the envelope returns `ok: false` with `error.kind == "spotify_no_device"` and a spoken explanation

#### Scenario: Next while current provider is Spotify hits Spotify Web API

- **WHEN** `current_provider == Spotify`
- **AND** a Spotify session is active on the named device
- **AND** an MCP client POSTs `{ "action": "next" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator calls `POST /v1/me/player/next` on the named device
- **AND** the response envelope is `{ "ok": true, "tool": "playback_control", "result": { "action": "next", "provider": "spotify" }, "error": null }`
- **AND** no TTS confirmation is spoken

#### Scenario: Restart while current provider is Spotify hits Spotify Web API seek

- **WHEN** `current_provider == Spotify`
- **AND** a Spotify session is active with a track playing at any position
- **AND** an MCP client POSTs `{ "action": "restart" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator calls `PUT /v1/me/player/seek?position_ms=0` on the named device
- **AND** the response envelope is `{ "ok": true, "tool": "playback_control", "result": { "action": "restart", "provider": "spotify" }, "error": null }`
- **AND** no TTS confirmation is spoken on success

#### Scenario: Restart while current provider is BBC on-demand seeks resolver to 0

- **WHEN** `current_provider == Bbc`
- **AND** the resolver `GET /state` reports `kind == "on_demand"` (a podcast or episode) with `position_s` greater than 0
- **AND** an MCP client POSTs `{ "action": "restart" }`
- **THEN** the orchestrator POSTs `{ "position_s": 0 }` to the resolver's `/seek` endpoint
- **AND** the resolver issues mpv IPC `seek 0 absolute` and the stream resumes from position 0
- **AND** the response envelope reports `ok: true` with `result.action == "restart"` and `result.provider == "bbc"`

#### Scenario: Previous while current provider is Spotify hits Spotify Web API

- **WHEN** `current_provider == Spotify`
- **AND** an MCP client POSTs `{ "action": "previous" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator calls `POST /v1/me/player/previous` on the named device
- **AND** the response envelope reports the Spotify Web API outcome
- **AND** no TTS confirmation is spoken on success

#### Scenario: Volume up while current provider is Spotify delegates to resolver host mixer

- **WHEN** `current_provider == Spotify`
- **AND** a Spotify session is active on the named device
- **AND** an MCP client POSTs `{ "action": "volume_up" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator does NOT call the Spotify Web API volume endpoints
- **AND** the orchestrator POSTs `{ "delta_percent": 10 }` to the resolver's `/volume/host` endpoint
- **AND** the envelope reports the resolver's outcome (post-adjustment host master volume in `result.volume_percent`)
- **AND** no TTS confirmation is spoken
- **AND** librespot's Connect-internal volume is unchanged (the orchestrator does not write to librespot)

#### Scenario: Volume up while current provider is BBC delegates to resolver host mixer

- **WHEN** `current_provider == Bbc`
- **AND** the resolver is currently playing BBC content
- **AND** an MCP client POSTs `{ "action": "volume_up" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator does NOT call the Spotify Web API
- **AND** the orchestrator POSTs `{ "delta_percent": 10 }` to the resolver's `/volume/host` endpoint
- **AND** the envelope reports the resolver's outcome (post-adjustment volume in `result.volume_percent`)

#### Scenario: Volume down while current provider is BBC delegates to resolver host mixer

- **WHEN** `current_provider == Bbc`
- **AND** an MCP client POSTs `{ "action": "volume_down" }`
- **THEN** the orchestrator POSTs `{ "delta_percent": -10 }` to the resolver's `/volume/host` endpoint
- **AND** the envelope reports `ok: true` on resolver success

## ADDED Requirements

### Requirement: BBC next/previous returns a graceful refusal

When `current_provider == Bbc` and a `playback_control` action of `next` or `previous` is received, the orchestrator SHALL NOT call the resolver, SHALL NOT call the Spotify Web API, and SHALL return an `ok: true` envelope describing the refusal. The envelope's `confirmation` field SHALL carry a spoken phrase (default: "there's nothing to skip on the radio") so the user receives audible acknowledgement that the system heard the command and chose not to act.

The envelope's `result.status` SHALL be `"not_supported_for_provider"` and `result.provider` SHALL be `"bbc"`. The activations buffer entry SHALL record `route_path` as the regex-fast path that claimed the utterance and the action attempted.

#### Scenario: Next while current provider is BBC returns a refusal envelope and speaks

- **WHEN** `current_provider == Bbc`
- **AND** the resolver is currently playing BBC content
- **AND** an MCP client POSTs `{ "action": "next" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator does NOT call the resolver
- **AND** the orchestrator does NOT call the Spotify Web API
- **AND** the response envelope is `{ "ok": true, "tool": "playback_control", "result": { "action": "next", "status": "not_supported_for_provider", "provider": "bbc" }, "error": null }`
- **AND** the response envelope's `confirmation` field instructs the satellite to speak "there's nothing to skip on the radio"
- **AND** BBC playback is unaffected (resolver `getState()` still reports `playing`)

#### Scenario: Previous while current provider is BBC returns a refusal envelope and speaks

- **WHEN** `current_provider == Bbc`
- **AND** an MCP client POSTs `{ "action": "previous" }`
- **THEN** the response envelope is `{ "ok": true, ..., "result": { "action": "previous", "status": "not_supported_for_provider", "provider": "bbc" }, ... }`
- **AND** the spoken confirmation is "there's nothing to skip on the radio"

### Requirement: BBC live restart routing

When `current_provider == Bbc` AND resolver `GET /state` reports the playing item is live radio AND a `playback_control` action of `restart` is received, the orchestrator SHALL perform a schedule-aware rewind:

1. Look up the BBC schedule for the active station via the Tier 2 schedule endpoint.
2. Identify the currently-airing programme (the one whose `start_time <= now < end_time`).
3. Compute `delta_s = floor((now_utc - programme.start_time).total_seconds())`.
4. POST `{ "position_s": delta_s, "mode": "relative_back_from_live" }` to the resolver's `POST /seek` endpoint.
5. If the resolver returns success, the response envelope SHALL be `{ "ok": true, "tool": "playback_control", "result": { "action": "restart", "provider": "bbc", "kind": "live", "rewound_s": delta_s, "programme_title": "<title>" }, "error": null }`. The `confirmation` field SHALL speak a phrase including the programme title (default template: "going back to the start of <programme_title>").
6. If the resolver returns `{ "ok": false, "error": { "kind": "seek_out_of_buffer" } }`, the orchestrator SHALL return an `ok: true` refusal envelope with `result.status == "rewind_out_of_buffer"` and spoken text "can't rewind that far on live radio".
7. If the BBC schedule lookup fails (network error, no current programme, Tier 2 unavailable), the orchestrator SHALL return an `ok: true` refusal envelope with `result.status == "schedule_unavailable"` and spoken text "couldn't find the start of this programme".
8. If resolver `GET /state` returns a network error or times out (the resolver is unreachable), the orchestrator SHALL return an `ok: true` refusal envelope with `result.status == "resolver_unavailable"` and spoken text "Sorry, I can't reach the player right now." This is distinct from a genuine idle/stopped state (`result.status == "nothing_playing"`) — the system heard the command but could not determine playback state.

The orchestrator MAY cache the schedule response per-station for up to 30 seconds to avoid re-fetching during a burst of "restart" requests.

#### Scenario: Restart while playing BBC live mid-programme seeks back to programme start

- **WHEN** `current_provider == Bbc`
- **AND** the resolver is playing BBC Radio 4 live
- **AND** the BBC schedule reports the current programme is "PM" with `start_time = 17:00:00 UTC`
- **AND** the current wall-clock time is `17:50:00 UTC`
- **AND** an MCP client POSTs `{ "action": "restart" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator POSTs `{ "position_s": 3000, "mode": "relative_back_from_live" }` to the resolver's `/seek` endpoint
- **AND** the response envelope is `{ "ok": true, "tool": "playback_control", "result": { "action": "restart", "provider": "bbc", "kind": "live", "rewound_s": 3000, "programme_title": "PM" }, ... }`
- **AND** the spoken confirmation includes "going back to the start of PM"

#### Scenario: Restart on BBC live when target is past HLS buffer

- **WHEN** `current_provider == Bbc`
- **AND** the resolver is playing BBC Radio 4 live
- **AND** the BBC schedule reports the current programme started 5 hours ago (beyond the HLS sliding window)
- **AND** an MCP client POSTs `{ "action": "restart" }`
- **THEN** the orchestrator POSTs the seek to the resolver
- **AND** the resolver returns `{ "ok": false, "error": { "kind": "seek_out_of_buffer" } }`
- **AND** the orchestrator returns `{ "ok": true, ..., "result": { "action": "restart", "status": "rewind_out_of_buffer", "provider": "bbc", "kind": "live" }, ... }`
- **AND** the spoken confirmation is "can't rewind that far on live radio"

#### Scenario: Restart on BBC live when schedule lookup fails

- **WHEN** `current_provider == Bbc`
- **AND** the resolver is playing BBC live radio
- **AND** the BBC Tier 2 schedule endpoint returns an HTTP 5xx or times out
- **AND** an MCP client POSTs `{ "action": "restart" }`
- **THEN** the orchestrator does NOT call the resolver's `/seek` endpoint
- **AND** the response envelope is `{ "ok": true, ..., "result": { "action": "restart", "status": "schedule_unavailable", "provider": "bbc", "kind": "live" }, ... }`
- **AND** the spoken confirmation is "couldn't find the start of this programme"

#### Scenario: Restart with nothing playing returns refusal

- **WHEN** the resolver `GET /state` reports `state == "idle"` (or `stopped`)
- **AND** an MCP client POSTs `{ "action": "restart" }`
- **THEN** the orchestrator does NOT call any provider
- **AND** the response envelope is `{ "ok": true, ..., "result": { "action": "restart", "status": "nothing_playing" }, ... }`
- **AND** the spoken confirmation is "nothing's playing to restart"

#### Scenario: Restart when resolver is unreachable returns resolver_unavailable refusal

- **WHEN** the resolver `GET /state` returns a network error or timeout
- **AND** an MCP client POSTs `{ "action": "restart" }`
- **THEN** the orchestrator does NOT call any provider
- **AND** the response envelope is `{ "ok": true, ..., "result": { "action": "restart", "status": "resolver_unavailable" }, ... }`
- **AND** the spoken confirmation is "Sorry, I can't reach the player right now."

### Requirement: Resolver exposes POST /seek for absolute and live-rewind seeking

The resolver SHALL expose `POST /seek` accepting a JSON body of two shapes:

- `{ "position_s": integer }` — absolute seek (used for on-demand restart). Equivalent to mpv IPC `seek <position_s> absolute`. The `position_s` SHALL be in `[0, duration_s]`; values outside the range SHALL clamp to the nearest valid position.
- `{ "position_s": integer, "mode": "relative_back_from_live" }` — for live HLS streams, seek backwards by `position_s` seconds from the live edge. Equivalent to mpv IPC `seek -<position_s> relative`. If the post-seek position falls outside the buffered HLS window, the resolver SHALL return HTTP 200 with `{ "ok": false, "error": { "kind": "seek_out_of_buffer", "buffered_s": <observed_buffer_seconds> } }` (NOT HTTP 5xx — this is a soft refusal, not a server fault).

`POST /seek` SHALL execute through `playbackSerial` so it cannot race with concurrent `/pause`/`/duck`/`/stop` operations.

`POST /seek` SHALL NOT spawn a new mpv process. If no mpv is currently playing (state `idle`/`stopped`), the response SHALL be HTTP 409 with an error envelope.

#### Scenario: POST /seek with absolute position 0 on an on-demand episode

- **WHEN** the resolver is playing an on-demand BBC episode at position 600s
- **AND** a client POSTs `{ "position_s": 0 }` to `/seek`
- **THEN** the resolver issues mpv IPC `seek 0 absolute`
- **AND** the response is `{ "ok": true, "position_s": 0 }` with HTTP 200

#### Scenario: POST /seek with relative_back_from_live within buffer

- **WHEN** the resolver is playing a live BBC HLS stream with at least 4000 seconds buffered
- **AND** a client POSTs `{ "position_s": 3000, "mode": "relative_back_from_live" }` to `/seek`
- **THEN** the resolver issues mpv IPC `seek -3000 relative`
- **AND** the response is `{ "ok": true, "rewound_s": 3000 }` with HTTP 200

#### Scenario: POST /seek with relative_back_from_live past buffer

- **WHEN** the resolver is playing a live BBC HLS stream with only ~2000 seconds buffered
- **AND** a client POSTs `{ "position_s": 5000, "mode": "relative_back_from_live" }` to `/seek`
- **THEN** the resolver attempts the seek; mpv reports failure or unchanged position
- **AND** the response is `{ "ok": false, "error": { "kind": "seek_out_of_buffer", "buffered_s": 2000 } }` with HTTP 200
- **AND** mpv playback is restored to the live edge if the seek attempt disrupted it

#### Scenario: POST /seek with nothing playing

- **WHEN** the resolver state is `idle`
- **AND** a client POSTs `{ "position_s": 0 }` to `/seek`
- **THEN** the response is HTTP 409 with `{ "ok": false, "error": { "kind": "no_active_playback" } }`

#### Scenario: POST /seek serialises with /pause

- **WHEN** the resolver is playing a BBC HLS stream
- **AND** a client POSTs `{ "position_s": 0 }` to `/seek` and `{}` to `/pause` in the same event-loop tick
- **THEN** the two operations execute one after the other (not interleaved)
- **AND** the final resolver state is coherent (either paused-at-0 or paused-at-previous-position depending on order, never an IPC-on-closed-socket error)

### Requirement: Resolver exposes POST /volume/host for host ALSA mixer control

The resolver SHALL expose `POST /volume/host` accepting a JSON body `{ "delta_percent": integer }` where `delta_percent` is in the range `[-100, 100]`. The resolver SHALL adjust the host ALSA `Master` mixer (or the device-configured mixer name) by the supplied delta, clamping the post-adjustment value to `[0, 100]`. The response SHALL be `{ "volume_percent": integer, "clamped": boolean }` on success, or an HTTP 5xx with an error envelope on failure.

This endpoint SHALL NOT touch mpv's per-instance `volume` property. mpv volume is reserved for ducking and SHALL remain controlled only by `/duck` and `/restore`.

#### Scenario: POST /volume/host with +10 raises host master from 40 to 50

- **WHEN** the host ALSA Master mixer is currently at 40%
- **AND** a client POSTs `{ "delta_percent": 10 }` to the resolver's `/volume/host`
- **THEN** the host mixer is set to 50%
- **AND** the response is `{ "volume_percent": 50, "clamped": false }` with HTTP 200

#### Scenario: POST /volume/host with +10 from 95 clamps to 100

- **WHEN** the host ALSA Master mixer is currently at 95%
- **AND** a client POSTs `{ "delta_percent": 10 }`
- **THEN** the host mixer is set to 100%
- **AND** the response is `{ "volume_percent": 100, "clamped": true }` with HTTP 200

#### Scenario: POST /volume/host does not modify mpv volume

- **WHEN** mpv is playing BBC content with mpv `volume` property at 70 (post-restore default)
- **AND** a client POSTs `{ "delta_percent": -10 }` to `/volume/host`
- **THEN** the host ALSA Master mixer drops by 10
- **AND** mpv's `volume` property is still 70

### Requirement: Volume changes apply as relative deltas with no read-modify-write race

Because volume routes to host ALSA on both providers and the resolver shells out to `amixer` with a relative delta (`+10%` / `-10%`), there is no read-modify-write race against a stale baseline. Two near-simultaneous voice "louder" commands SHALL produce two distinct `+10%` steps against the live mixer state, summing to a +20% step in net effect (subject to amixer's dB-scale quantization and the `[0, 100]` clamp). The orchestrator SHALL NOT hold a per-provider volume mutex; serialization comes from the resolver's axum handler scheduling.

#### Scenario: Two rapid louder commands step host master twice

- **WHEN** the host ALSA Master mixer is at 40%
- **AND** two `{ "action": "volume_up" }` POSTs arrive at `/mcp/tools/playback_control` within 50 ms of each other (`current_provider` is either Spotify or BBC)
- **THEN** the orchestrator POSTs `{ "delta_percent": 10 }` to `/volume/host` twice
- **AND** the resolver invokes `amixer sset Master 10%+` twice
- **AND** the final host Master is 60% (subject to amixer's relative-step quantization and the `[0, 100]` clamp)
