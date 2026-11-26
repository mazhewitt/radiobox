## Purpose

The orchestrator dispatches voice-initiated playback control actions through provider-aware branching, routing BBC actions to the resolver and Spotify actions through their respective APIs.
## Requirements
### Requirement: Orchestrator delegates all playback to the resolver

The orchestrator SHALL delegate all **BBC** playback operations to the resolver via the resolver's `POST /play`, `POST /pause`, `POST /stop`, and `GET /state` endpoints. The orchestrator SHALL hold no BBC stream URLs, no BBC cookie material, and no tier-selection logic on the BBC playback path. The orchestrator SHALL NOT spawn mpv, ssh-shell out to a remote mpv, or fetch BBC stream segments. The orchestrator's MCP `play_live_radio`, `play_audio`, and BBC-routed `now_playing` / `playback_control` handlers SHALL forward to the corresponding resolver endpoints and map the resolver's response envelope into the existing slice-5 MCP envelope.

Spotify playback is OUT OF SCOPE for this requirement. Spotify operations are owned by the orchestrator's in-process Spotify Web API client and a separate librespot Quadlet container; the resolver is not involved in Spotify search, play, pause, resume, or now-playing. See the `spotify-playback` and `playback` Spotify-routing requirements for the Spotify path.

#### Scenario: Orchestrator has no BBC playback target enum or mpv invocation

- **WHEN** an operator runs `git grep -n 'PlaybackTarget\|LocalMpv\|VmMpv\|spawn_mpv\|exec.*mpv' crates/radiobox-orchestrator/src/`
- **THEN** there are no matches outside of test or migration-stub files
- **AND** `crates/radiobox-orchestrator/src/playback.rs` and `crates/radiobox-orchestrator/src/playback/` do not exist as production code

#### Scenario: play_live_radio forwards to resolver /play

- **WHEN** an MCP client POSTs `{ "station": "radio4", "heard_text": "..." }` to `/mcp/tools/play_live_radio`
- **THEN** the orchestrator POSTs `{ "kind": "live_radio", "name": "radio4" }` to the resolver's `/play`
- **AND** the orchestrator forwards the resolver's response envelope into the MCP envelope's `result` field
- **AND** the orchestrator's MCP envelope does not contain a stream URL

#### Scenario: playback_control forwards pause/stop to resolver when current provider is BBC

- **WHEN** `current_provider == Bbc`
- **AND** an MCP client POSTs `{ "action": "pause" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator POSTs to the resolver's `/pause`
- **AND** the orchestrator forwards the resolver's response into the MCP envelope
- **WHEN** `current_provider == Bbc`
- **AND** an MCP client POSTs `{ "action": "stop" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator POSTs to the resolver's `/stop`

#### Scenario: now_playing reads resolver /state when current provider is BBC

- **WHEN** `current_provider == Bbc`
- **AND** an MCP client GETs `/mcp/tools/now_playing`
- **THEN** the orchestrator GETs the resolver's `/state`
- **AND** maps the body into the MCP envelope's `result` field
- **AND** the response shape includes `state`, `title`, `position_s`, `duration_s`, `source` — but no `stream_url`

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
- **AND** the first stop/pause after restart routes to the resolver (a no-op if no BBC playback is active)
- **AND** a bare resume after restart, before any BBC play this session, calls no backend and fails with `playback_failed` "no previous playback to resume"

### Requirement: playback_control routes by current_provider

The orchestrator's `playback_control` handler SHALL branch on `current_provider` for every action. When `Spotify`:

- `pause` and `stop` SHALL call `PUT /v1/me/player/pause` via the Spotify Web API client with no device id, so they act on the account's active Spotify session wherever it is playing: "stop" stops the music even when someone has moved the session to a phone (decided 2026-11-24). Only the wake-word pause is aimed at the Radiobox device; see the `audio-duck-on-wake` capability.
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
- **AND** the orchestrator calls `PUT /v1/me/player/pause` with no device id, which pauses the account's active Spotify session (the Radiobox, unless the session has been moved to another device)
- **AND** the response envelope reports the Spotify Web API outcome

#### Scenario: Stop while current provider is Spotify maps to pause

- **WHEN** `current_provider == Spotify`
- **AND** an MCP client POSTs `{ "action": "stop" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator calls `PUT /v1/me/player/pause` with no device id (NOT an `mpv stop` against the resolver)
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

#### Scenario: Previous while current provider is Spotify hits Spotify Web API

- **WHEN** `current_provider == Spotify`
- **AND** an MCP client POSTs `{ "action": "previous" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator calls `POST /v1/me/player/previous` on the named device
- **AND** the response envelope reports the Spotify Web API outcome
- **AND** no TTS confirmation is spoken on success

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

### Requirement: BBC next/previous returns a graceful refusal

When `current_provider == Bbc` and a `playback_control` action of `next` or `previous` is received, the orchestrator SHALL NOT call the resolver, SHALL NOT call the Spotify Web API, and SHALL return an `ok: true` envelope describing the refusal. On the voice path, the outcome's `confirmation` SHALL carry a spoken phrase (default: "there's nothing to skip on the radio") so the user receives audible acknowledgement that the system heard the command and chose not to act. The MCP envelope has no `confirmation` field and speaks nothing.

The envelope's `result.status` SHALL be `"not_supported_for_provider"` and `result.provider` SHALL be `"bbc"`. The activations buffer entry SHALL record `route_path` as the regex-fast path that claimed the utterance and the action attempted.

#### Scenario: Next while current provider is BBC returns a refusal envelope and speaks

- **WHEN** `current_provider == Bbc`
- **AND** the resolver is currently playing BBC content
- **AND** an MCP client POSTs `{ "action": "next" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator does NOT call the resolver
- **AND** the orchestrator does NOT call the Spotify Web API
- **AND** the response envelope is `{ "ok": true, "tool": "playback_control", "result": { "action": "next", "status": "not_supported_for_provider", "provider": "bbc" }, "error": null }`
- **AND** the MCP envelope carries no `confirmation` field (the MCP `Envelope` has no such slot)
- **AND** when the same refusal comes from a voice "next" / "skip", the voice outcome's confirmation speaks "there's nothing to skip on the radio"
- **AND** BBC playback is unaffected (resolver `getState()` still reports `playing`)

#### Scenario: Previous while current provider is BBC returns a refusal envelope and speaks

- **WHEN** `current_provider == Bbc`
- **AND** an MCP client POSTs `{ "action": "previous" }`
- **THEN** the response envelope is `{ "ok": true, ..., "result": { "action": "previous", "status": "not_supported_for_provider", "provider": "bbc" }, ... }` with no `confirmation` field
- **AND** when the same refusal comes from a voice "previous" / "go back", the spoken confirmation is "there's nothing to skip on the radio"

### Requirement: BBC live restart routing

When `current_provider == Bbc` AND resolver `GET /state` reports the playing item is live radio AND a `playback_control` action of `restart` is received, the orchestrator SHALL perform a schedule-aware rewind:

1. Look up the BBC schedule for the active station via the Tier 2 schedule endpoint.
2. Identify the currently-airing programme (the one whose `start_time <= now < end_time`).
3. Compute `delta_s = floor((now_utc - programme.start_time).total_seconds())`.
4. POST `{ "position_s": delta_s, "mode": "relative_back_from_live" }` to the resolver's `POST /seek` endpoint.
5. If the resolver returns success, the response envelope SHALL be `{ "ok": true, "tool": "playback_control", "result": { "action": "restart", "provider": "bbc", "kind": "live", "rewound_s": delta_s, "programme_title": "<title>" }, "error": null }`. The `confirmation` field SHALL speak a phrase including the programme title (default template: "going back to the start of <programme_title>"). When the resolver's success response reports a `rewound_s` shorter than `delta_s` (the programme started before the oldest point of the rewind window, so the resolver landed on that oldest point), `result.rewound_s` SHALL carry the distance actually rewound and the confirmation SHALL NOT claim to be at the start of the programme; it SHALL say that playback has gone back as far as it can (default template: "I can't go back to the start of <programme_title>, so I've gone back as far as I can").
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

#### Scenario: Restart on BBC live when the programme started before the rewind window

- **WHEN** `current_provider == Bbc`
- **AND** the resolver is playing BBC Radio 4 live on the master URL
- **AND** the BBC schedule reports the current programme started 7 hours ago (`delta_s = 25200`)
- **AND** an MCP client POSTs `{ "action": "restart" }`
- **AND** the resolver answers the seek with `{ "ok": true, "rewound_s": 21600, "swapped": true }` (it landed on the oldest point of a ~6 h snapshot)
- **THEN** the response envelope is `{ "ok": true, ..., "result": { "action": "restart", "provider": "bbc", "kind": "live", "rewound_s": 21600, "programme_title": "<title>" }, ... }`
- **AND** the spoken confirmation says playback has gone back as far as it can (default: "I can't go back to the start of <title>, so I've gone back as far as I can")
- **AND** the spoken confirmation does NOT say "going back to the start of <title>"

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

The resolver SHALL expose `POST /seek` accepting a JSON body of five shapes:

- `{ "position_s": integer }` — absolute seek (used for on-demand restart). Equivalent to mpv IPC `seek <position_s> absolute`. The `position_s` SHALL be in `[0, duration_s]`; values outside the range SHALL clamp to the nearest valid position.
- `{ "position_s": integer, "mode": "relative_back_from_live" }` — for live HLS streams, seek backwards by `position_s` seconds from the live edge. Behaviour depends on which URL mpv is currently playing:
  - **mpv is on BBC's master live URL** (live mode): the resolver SHALL kill mpv, restart it on the local shim URL (`/live-shim/<station>.m3u8`), wait for mpv to reach `playing` on the new manifest, then issue `seek <new_duration - position_s> absolute`. The resolver SHALL respond once mpv reports `playing` post-seek.
  - **mpv is already on the shim URL** (rewound mode): the resolver SHALL issue an mpv IPC `seek -<position_s> relative` directly, with no respawn. The resolver SHALL pre-check the seek target against mpv's `seekable` and `time-pos` (the shim manifest is VOD-shaped, so the reachable history is `time-pos`; `demuxer-cache-state.seekable-ranges` is only the fallback when `seekable` is not `true`, and NOT `demuxer-cache-time`). If the target falls outside the seekable window, the response SHALL be `{ "ok": false, "error": { "kind": "seek_out_of_buffer", "buffered_s": <earliest-seekable-distance-from-now> } }` without attempting the seek.
- `{ "mode": "live_edge" }` — return to the current wall-clock live edge.
  - **mpv is on the shim URL** (rewound): the resolver SHALL kill mpv and restart it on BBC's master live URL. Response is `{ "ok": true, "mode": "live_edge", "swapped": true }` once mpv reaches `playing` on the master URL.
  - **mpv is already on the master live URL**: the resolver SHALL NOT kill or respawn mpv. Response is `{ "ok": true, "mode": "live_edge", "swapped": false }` (no-op).
  - **no live-radio session active** (state `idle`/`stopped`, or current content is not live): response is HTTP 409 with `{ "ok": false, "error": { "kind": "no_active_live_playback" } }`.
- `{ "delta_s": integer, "mode": "relative_on_demand" }` — for finite-duration on-demand content, the resolver SHALL read mpv's current `time-pos`, compute `target = clamp(time-pos + delta_s, 0, duration_s - 2)`, and issue `seek <target> absolute`. The response SHALL be `{ "ok": true, "position_s": <target>, "clamped": "begin"|"end"|null }` where `clamped` is `"begin"` if `time-pos + delta_s < 0`, `"end"` if `time-pos + delta_s >= duration_s`, else `null`. If the current playing item is live (not on-demand), the response SHALL be HTTP 409 with `{ "ok": false, "error": { "kind": "wrong_kind", "expected": "on_demand" } }`.
- `{ "delta_s": integer, "mode": "relative_within_buffer" }` — for live HLS streams, branches by mpv's current URL:
  - **mpv is on the master live URL**: `delta_s < 0` SHALL be treated equivalently to `{ "position_s": -delta_s, "mode": "relative_back_from_live" }` (kill+restart on shim). `delta_s >= 0` SHALL respond `{ "ok": true, "status": "at_live_edge" }` without mutating mpv state.
  - **mpv is on the shim URL**: for the rewind branch the resolver SHALL act as `relative_back_from_live` and pre-check against mpv's `seekable` and `time-pos`; for the forward branch the resolver SHALL read `demuxer-cache-state.seekable-ranges` and:
    - if `delta_s < 0` and the target is within the rewind window, issue `seek <delta_s> relative` and respond `{ "ok": true, "status": "seeked", "rewound_s": <n> }`;
    - if `delta_s < 0` and the target is outside the rewind window, respond `{ "ok": false, "error": { "kind": "seek_out_of_buffer", "buffered_s": <observed> } }` without mutating mpv state;
    - if `delta_s >= 0` and `time-pos + delta_s` is strictly less than the live-edge position, issue `seek <delta_s> relative` and respond `{ "ok": true, "status": "seeked", "position_s": <new> }`;
    - if `delta_s >= 0` and `time-pos + delta_s` is at or past the live-edge position, kill mpv and restart it on the master URL (reuses the `live_edge` machinery), and respond `{ "ok": true, "status": "swapped_to_live" }` once mpv reaches `playing` on the master URL.
  - **no live-radio session active**: response is HTTP 409 with `{ "ok": false, "error": { "kind": "no_active_live_playback" } }`.

`POST /seek` SHALL execute through `playbackSerial` so it cannot race with concurrent `/pause`/`/duck`/`/stop` operations. The mode-swap branches (`relative_back_from_live` on master URL → shim URL, `relative_within_buffer` on shim URL → master URL, and `live_edge` on shim URL → master URL) share the same kill+restart machinery used by the auto-swap (see "Resolver auto-swaps back to live URL near shim EOF" requirement).

`POST /seek` SHALL NOT spawn a new mpv process via the absolute mode or the `relative_on_demand` mode. If no mpv is currently playing (state `idle`/`stopped`) and the mode is not `live_edge`, the response SHALL be HTTP 409 with an error envelope.

#### Scenario: POST /seek with absolute position 0 on an on-demand episode

- **WHEN** the resolver is playing an on-demand BBC episode at position 600s
- **AND** a client POSTs `{ "position_s": 0 }` to `/seek`
- **THEN** the resolver issues mpv IPC `seek 0 absolute`
- **AND** the response is `{ "ok": true, "position_s": 0 }` with HTTP 200

#### Scenario: POST /seek with relative_back_from_live triggers shim swap on live URL

- **WHEN** mpv is currently playing BBC's master live URL (live mode)
- **AND** a client POSTs `{ "position_s": 1800, "mode": "relative_back_from_live" }` to `/seek`
- **THEN** the resolver kills mpv, restarts on the local shim URL (`/live-shim/bbc_radio_fourfm.m3u8`), waits for `playing` state
- **AND** issues `seek <new_duration - 1800> absolute` to land 1800s back from the new snapshot's live edge
- **AND** the response is `{ "ok": true, "rewound_s": 1800, "swapped": true }` with HTTP 200
- **AND** the audible gap covers the mpv kill-and-respawn (orchestrator covers with TTS "restarting the programme")

#### Scenario: POST /seek with relative_back_from_live on already-shim playback is a pure seek

- **WHEN** mpv is already playing the shim URL (a prior rewind landed it there), reporting `seekable == true` and `time-pos` of approximately 6 hours
- **AND** a client POSTs `{ "position_s": 600, "mode": "relative_back_from_live" }` to `/seek`
- **THEN** the resolver reads mpv's `seekable` and `time-pos` (the shim manifest is VOD-shaped, so the reachable history is `time-pos`; `demuxer-cache-state.seekable-ranges` only reports mpv's RAM cache) and confirms 600s is not more than `time-pos`
- **AND** the resolver issues mpv IPC `seek -600 relative` with no respawn
- **AND** the response is `{ "ok": true, "rewound_s": 600 }` with HTTP 200 (no `swapped` key; consumers treat its absence as no swap)

#### Scenario: POST /seek with relative_back_from_live past the rewind window

- **WHEN** mpv is on the shim URL with a seekable range of approximately 6 hours
- **AND** a client POSTs `{ "position_s": 25000, "mode": "relative_back_from_live" }` to `/seek` (7 h, beyond the manifest window)
- **THEN** the resolver reads `demuxer-cache-state.seekable-ranges`, observes the earliest seekable distance is below 25000s
- **AND** the resolver returns `{ "ok": false, "error": { "kind": "seek_out_of_buffer", "buffered_s": <observed> } }` with HTTP 200
- **AND** does NOT issue the seek IPC command
- **AND** mpv playback continues uninterrupted

#### Scenario: POST /seek with mode live_edge swaps shim → master URL

- **WHEN** mpv is currently playing the shim URL (rewound), 25 minutes behind the snapshot's live edge
- **AND** a client POSTs `{ "mode": "live_edge" }` to `/seek`
- **THEN** the resolver kills mpv and restarts on BBC's master live URL
- **AND** the response is `{ "ok": true, "mode": "live_edge", "swapped": true }` with HTTP 200 once mpv reaches `playing` on the master URL
- **AND** the audible gap covers the mpv kill-and-respawn time (orchestrator covers with TTS "returning to live")

#### Scenario: POST /seek with mode live_edge on already-live playback is a no-op

- **WHEN** mpv is already playing BBC's master live URL
- **AND** a client POSTs `{ "mode": "live_edge" }` to `/seek`
- **THEN** the resolver does NOT kill or respawn mpv
- **AND** the response is `{ "ok": true, "mode": "live_edge", "swapped": false }` with HTTP 200

#### Scenario: POST /seek with mode live_edge when nothing live is playing

- **WHEN** the resolver state is `idle`, or the current playing item is an on-demand episode, or the current provider is Spotify
- **AND** a client POSTs `{ "mode": "live_edge" }` to `/seek`
- **THEN** the response is HTTP 409 with `{ "ok": false, "error": { "kind": "no_active_live_playback" } }`
- **AND** no mpv state is mutated

#### Scenario: POST /seek with nothing playing

- **WHEN** the resolver state is `idle`
- **AND** a client POSTs `{ "position_s": 0 }` to `/seek`
- **THEN** the response is HTTP 409 with `{ "ok": false, "error": { "kind": "no_active_playback" } }`

#### Scenario: POST /seek serialises with /pause

- **WHEN** the resolver is playing a BBC HLS stream
- **AND** a client POSTs `{ "position_s": 0 }` to `/seek` and `{}` to `/pause` in the same event-loop tick
- **THEN** the two operations execute one after the other (not interleaved)
- **AND** the final resolver state is coherent (either paused-at-0 or paused-at-previous-position depending on order, never an IPC-on-closed-socket error)

#### Scenario: POST /seek with relative_on_demand moves on-demand position by signed delta

- **WHEN** mpv is playing an on-demand BBC episode at `time-pos == 600`, `duration_s == 1800`
- **AND** a client POSTs `{ "delta_s": -300, "mode": "relative_on_demand" }` to `/seek`
- **THEN** the resolver computes `target = clamp(300, 0, 1798) == 300`
- **AND** issues mpv IPC `seek 300 absolute`
- **AND** the response is `{ "ok": true, "position_s": 300, "clamped": null }`

#### Scenario: POST /seek with relative_on_demand clamps at end and signals clamped="end"

- **WHEN** mpv is playing an on-demand BBC episode at `time-pos == 1750`, `duration_s == 1800`
- **AND** a client POSTs `{ "delta_s": 120, "mode": "relative_on_demand" }` to `/seek`
- **THEN** the resolver computes `target = clamp(1870, 0, 1798) == 1798`
- **AND** issues mpv IPC `seek 1798 absolute`
- **AND** the response is `{ "ok": true, "position_s": 1798, "clamped": "end" }`

#### Scenario: POST /seek with relative_on_demand clamps at begin and signals clamped="begin"

- **WHEN** mpv is playing an on-demand BBC episode at `time-pos == 60`
- **AND** a client POSTs `{ "delta_s": -300, "mode": "relative_on_demand" }` to `/seek`
- **THEN** the resolver computes `target = clamp(-240, 0, duration_s - 2) == 0`
- **AND** issues mpv IPC `seek 0 absolute`
- **AND** the response is `{ "ok": true, "position_s": 0, "clamped": "begin" }`

#### Scenario: POST /seek with relative_on_demand on a live session returns wrong_kind

- **WHEN** mpv is playing a BBC live URL (master or shim)
- **AND** a client POSTs `{ "delta_s": -300, "mode": "relative_on_demand" }` to `/seek`
- **THEN** the response is HTTP 409 with `{ "ok": false, "error": { "kind": "wrong_kind", "expected": "on_demand" } }`
- **AND** no mpv state is mutated

#### Scenario: POST /seek with relative_within_buffer forward inside the buffer is a pure seek

- **WHEN** mpv is on the BBC shim URL, 600s behind the snapshot's live edge
- **AND** a client POSTs `{ "delta_s": 120, "mode": "relative_within_buffer" }` to `/seek`
- **THEN** the resolver issues mpv IPC `seek +120 relative`
- **AND** the response is `{ "ok": true, "status": "seeked", "position_s": <new> }`
- **AND** mpv remains on the shim URL (no respawn)

#### Scenario: POST /seek with relative_within_buffer forward across the live edge swaps to master

- **WHEN** mpv is on the BBC shim URL, 300s behind the snapshot's live edge
- **AND** a client POSTs `{ "delta_s": 600, "mode": "relative_within_buffer" }` to `/seek`
- **THEN** the resolver observes that the target is at or past the live edge
- **AND** kills mpv and restarts on the master URL (reuses the `live_edge` machinery)
- **AND** the response is `{ "ok": true, "status": "swapped_to_live" }` once mpv reaches `playing` on the master URL

#### Scenario: POST /seek with relative_within_buffer forward on master URL is at_live_edge

- **WHEN** mpv is on the BBC master live URL
- **AND** a client POSTs `{ "delta_s": 60, "mode": "relative_within_buffer" }` to `/seek`
- **THEN** the resolver does NOT mutate mpv state
- **AND** the response is `{ "ok": true, "status": "at_live_edge" }`

#### Scenario: POST /seek with relative_within_buffer negative on shim path reuses rewind precheck

- **WHEN** mpv is on the BBC shim URL, reporting `seekable == true` and `time-pos` of approximately 600s
- **AND** a client POSTs `{ "delta_s": -300, "mode": "relative_within_buffer" }` to `/seek`
- **THEN** the resolver handles it as `{ "position_s": 300, "mode": "relative_back_from_live" }`: it reads mpv's `seekable` and `time-pos` and confirms 300s is not more than `time-pos`
- **AND** issues mpv IPC `seek -300 relative`
- **AND** the response is `{ "ok": true, "status": "seeked", "rewound_s": 300 }`

#### Scenario: POST /seek with relative_within_buffer negative past the rewind window

- **WHEN** mpv is on the BBC shim URL about 600s into it (`seekable: true`, `time-pos` ≈ 600)
- **AND** a client POSTs `{ "delta_s": -1800, "mode": "relative_within_buffer" }` to `/seek`
- **THEN** the resolver takes `time-pos` as the backward headroom and observes it is below 1800s (on the shim it does not consult `demuxer-cache-state.seekable-ranges`, which there is only mpv's RAM cache)
- **AND** the response is `{ "ok": false, "error": { "kind": "seek_out_of_buffer", "buffered_s": <observed> } }`
- **AND** mpv playback continues uninterrupted

#### Scenario: POST /seek with relative_within_buffer when nothing live is playing

- **WHEN** the resolver state is `idle`, or the current playing item is an on-demand episode, or the current provider is Spotify
- **AND** a client POSTs `{ "delta_s": 60, "mode": "relative_within_buffer" }` to `/seek`
- **THEN** the response is HTTP 409 with `{ "ok": false, "error": { "kind": "no_active_live_playback" } }`

### Requirement: Resolver exposes POST /volume/host for zone-aware speaker volume control

The resolver SHALL expose `POST /volume/host` accepting one of two JSON body shapes:

- `{ "delta_percent": integer }` — signed integer in `[-100, 100]`. The resolver SHALL adjust the active content zone's volume by the supplied delta, clamping the post-adjustment value to `[0, 100]`.
- `{ "absolute_percent": integer }` — integer in `[0, 100]`. The resolver SHALL set the active content zone's volume to the supplied value. Values outside the range SHALL clamp to the nearest valid bound; the response SHALL report `clamped: true` when clamping occurred.

The adjustment target depends on the active content zone (see capability `speaker-zones`):

- When the active zone is `kitchen`, the resolver SHALL adjust the host ALSA mixer (`Master`, or the device-configured mixer name) via `amixer sset <control> <N>%+` / `<N>%-` / `<N>%`.
- When the active zone is `living_room`, the resolver SHALL adjust the volume via the `pyatv` sidecar (`set_volume`), which propagates to the Onkyo over AirPlay; no `amixer` call SHALL be made. The resolver SHALL cap the living-room volume at a safe maximum (the Onkyo is a high-power amplifier). This safe cap is the living-room zone's **valid upper bound**: a request above the cap is clamped down to it and the response SHALL report `clamped: true` (the same `clamped` semantics as the `[0, 100]` bound on the kitchen path — `clamped` does not distinguish "hit the cap" from "hit 100").

The resolver SHALL read back the post-adjustment volume of the active target to populate `volume_percent` and to compute `delta_percent` adjustments: the `kitchen` path reads via `amixer sget` (as today); the `living_room` path reads the volume from the `pyatv` sidecar (`atv.audio.volume`), which is already a 0–100 percent scale, so no float conversion is needed. The AirPlay backend updates `atv.audio.volume` via a push notification, so when the device read is momentarily unavailable the sidecar SHALL report the (capped) target it just set rather than a stale or fabricated value. `volume_percent` is **per-zone-relative** — it reflects the active zone's own device level and is not perceptually matched across zones (50% in the kitchen and 50% on the Onkyo need not be equally loud).

The resolver SHALL reject bodies that contain both fields, or neither field, with HTTP 400 and an error envelope.

The response SHALL be `{ "volume_percent": integer, "clamped": boolean }` on success, or an HTTP 5xx with an error envelope on failure. `volume_percent` is the observed post-adjustment volume of the active zone's target.

This endpoint SHALL NOT touch mpv's per-instance `volume` property. mpv volume is reserved for ducking and SHALL remain controlled only by `/duck` and `/restore`.

#### Scenario: POST /volume/host with +10 raises host master from 40 to 50

- **WHEN** the active zone is `kitchen` and the host ALSA Master mixer is currently at 40%
- **AND** a client POSTs `{ "delta_percent": 10 }` to the resolver's `/volume/host`
- **THEN** the host mixer is set to 50%
- **AND** the response is `{ "volume_percent": 50, "clamped": false }` with HTTP 200

#### Scenario: POST /volume/host with +10 from 95 clamps to 100

- **WHEN** the active zone is `kitchen` and the host ALSA Master mixer is currently at 95%
- **AND** a client POSTs `{ "delta_percent": 10 }`
- **THEN** the host mixer is set to 100%
- **AND** the response is `{ "volume_percent": 100, "clamped": true }` with HTTP 200

#### Scenario: POST /volume/host with absolute_percent 70 sets host master to 70

- **WHEN** the active zone is `kitchen` and the host ALSA Master mixer is currently at 30%
- **AND** a client POSTs `{ "absolute_percent": 70 }` to the resolver's `/volume/host`
- **THEN** the resolver invokes `amixer sset Master 70%`
- **AND** the response is `{ "volume_percent": 70, "clamped": false }` with HTTP 200

#### Scenario: POST /volume/host targets the pyatv sidecar when zone is living_room

- **WHEN** the active zone is `living_room`
- **AND** a client POSTs `{ "delta_percent": 10 }` to `/volume/host`
- **THEN** the resolver raises the living-room volume via the `pyatv` sidecar (`set_volume`), within the safe cap
- **AND** no `amixer` call is made
- **AND** the response is `{ "volume_percent": <new percent>, "clamped": false }` with HTTP 200

#### Scenario: POST /volume/host with absolute_percent 0 sets host master to 0

- **WHEN** the active zone is `kitchen`
- **AND** a client POSTs `{ "absolute_percent": 0 }` to `/volume/host`
- **THEN** the resolver invokes `amixer sset Master 0%`
- **AND** the response is `{ "volume_percent": 0, "clamped": false }` with HTTP 200

#### Scenario: POST /volume/host with absolute_percent 150 is rejected with 400

- **WHEN** a client POSTs `{ "absolute_percent": 150 }` to `/volume/host`
- **THEN** the resolver responds HTTP 400 (Fastify schema rejection on `maximum: 100`)
- **AND** the active zone's volume is unchanged

#### Scenario: POST /volume/host with both delta_percent and absolute_percent is rejected

- **WHEN** a client POSTs `{ "delta_percent": 10, "absolute_percent": 70 }` to `/volume/host`
- **THEN** the resolver responds HTTP 400 with an error envelope
- **AND** the active zone's volume is unchanged

#### Scenario: POST /volume/host with neither delta_percent nor absolute_percent is rejected

- **WHEN** a client POSTs `{}` to `/volume/host`
- **THEN** the resolver responds HTTP 400 with an error envelope
- **AND** the active zone's volume is unchanged

#### Scenario: POST /volume/host does not modify mpv volume

- **WHEN** mpv is playing BBC content with mpv `volume` property at 70 (post-restore default)
- **AND** a client POSTs `{ "delta_percent": -10 }` to `/volume/host`
- **THEN** the active zone's volume drops by 10
- **AND** mpv's `volume` property is still 70

### Requirement: Volume changes apply as relative deltas with no read-modify-write race

Because volume routes to host ALSA on both providers and the resolver shells out to `amixer` with a relative delta (`+10%` / `-10%`), there is no read-modify-write race against a stale baseline. Two near-simultaneous voice "louder" commands SHALL produce two distinct `+10%` steps against the live mixer state, summing to a +20% step in net effect (subject to amixer's dB-scale quantization and the `[0, 100]` clamp). The orchestrator SHALL NOT hold a per-provider volume mutex; serialization comes from the resolver's axum handler scheduling.

#### Scenario: Two rapid louder commands step host master twice

- **WHEN** the host ALSA Master mixer is at 40%
- **AND** two `{ "action": "volume_up" }` POSTs arrive at `/mcp/tools/playback_control` within 50 ms of each other (`current_provider` is either Spotify or BBC)
- **THEN** the orchestrator POSTs `{ "delta_percent": 10 }` to `/volume/host` twice
- **AND** the resolver invokes `amixer sset Master 10%+` twice
- **AND** the final host Master is 60% (subject to amixer's relative-step quantization and the `[0, 100]` clamp)

### Requirement: now_playing reads from current_provider

The orchestrator's `now_playing` handler SHALL branch on `current_provider`. When `Spotify`, the handler SHALL call `GET /v1/me/player/currently-playing` on the Spotify Web API and map the response into the standard MCP envelope. When `Bbc`, the handler retains today's behaviour of reading from the resolver's `/state` endpoint.

The MCP envelope shape returned for Spotify-sourced now-playing SHALL include `state`, `title`, `position_s`, `duration_s`, and `source = "spotify"`. It SHALL NOT include a `stream_url` field (no URL is involved on the Spotify path).

When the Spotify branch resolves to `state = "playing"` (i.e. a track is actively streaming), the handler SHALL NOT attach a spoken TTS confirmation to the envelope. librespot holds the ALSA sink exclusively (or, on Pi, shares it via dmix but the music is itself the answer); speaking over the track is poor UX, and on UTM piper would compete for `default` and fail with `aplay: Device or resource busy`. Idle, error, and non-playing Spotify states SHALL still produce a spoken confirmation as they do for BBC.

#### Scenario: now_playing while current provider is Spotify hits Spotify Web API

- **WHEN** `current_provider == Spotify`
- **AND** an MCP client GETs `/mcp/tools/now_playing`
- **THEN** the orchestrator calls `GET /v1/me/player/currently-playing`
- **AND** maps the response to `{ state, title, position_s, duration_s, source: "spotify" }`
- **AND** the envelope contains no `stream_url` field

#### Scenario: now_playing reports idle when Spotify is the provider but nothing is playing

- **WHEN** `current_provider == Spotify`
- **AND** Spotify's `/currently-playing` returns 204 (no content currently playing)
- **AND** an MCP client GETs `/mcp/tools/now_playing`
- **THEN** the response is HTTP 200 with `result.state: "idle"`, `result.title: null`, `result.source: "spotify"`

#### Scenario: now_playing suppresses TTS when Spotify is actively playing

- **WHEN** `current_provider == Spotify`
- **AND** Spotify's `/currently-playing` returns a 200 with an item (state will be `playing`)
- **AND** a voice client triggers `now_playing` (e.g. "what's playing")
- **THEN** the response envelope contains `result.state: "playing"`, `result.title`, `result.source: "spotify"`
- **AND** the envelope does NOT contain a `result.tts` diagnostic field
- **AND** the orchestrator does NOT issue any piper / TTS request for this turn

#### Scenario: now_playing still speaks when Spotify is idle

- **WHEN** `current_provider == Spotify`
- **AND** Spotify's `/currently-playing` returns 204 or `item: null` (state will be `idle`)
- **AND** a voice client triggers `now_playing`
- **THEN** the envelope contains `result.state: "idle"`, `result.source: "spotify"`
- **AND** the orchestrator issues a piper / TTS request ("Nothing is playing.")
- **AND** the envelope's `result.tts` diagnostic is populated

### Requirement: Resolver serializes all caller-initiated mutating playback operations

The resolver's playback module SHALL execute every public mutating playback operation initiated by an HTTP route handler through a single in-process FIFO queue (`playbackSerial`), such that no two caller-initiated mutating operations are ever in flight at the same time. The operations covered by this requirement are: starting playback, stopping playback, pausing, unpausing, ducking volume, and restoring volume — i.e. the public functions invoked from `playRoute.ts`.

The serialization SHALL be enforced inside the playback module, not by the HTTP route handlers or any external caller. Read-only operations (state queries, configuration getters) are NOT covered and MAY execute concurrently.

Internal timer-driven teardowns (watchdog respawn, spawn-to-playing timeout) are covered by the separate "Watchdog and spawn-timeout teardowns execute through the playback queue" requirement below — those paths MUST NOT tear down `mpvProcess` or close the IPC socket outside `playbackSerial`.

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

### Requirement: Watchdog and spawn-timeout teardowns execute through the playback queue

The resolver's playback module SHALL execute the watchdog-driven respawn (`performWatchdogRespawn`) and the spawn-to-playing timeout's mpv teardown (`spawnTimeoutTimer`'s `setTimeout` callback) through `playbackSerial`, such that no internal timer-driven kill of `mpvProcess` (or close of the mpv IPC socket) can be in flight at the same time as a queued caller-initiated mutator body (`pausePlaybackBody`, `unpausePlaybackBody`, `duckPlaybackBody`, `restorePlaybackBody`, `startPlaybackBody`, `stopPlaybackBody`).

Implementation pattern: the kill-then-respawn sequence inside `performWatchdogRespawn` SHALL run inside a single `playbackSerial(...)` body that calls an internal non-queueing kill helper (e.g., `killMpvInternal`) followed by `startPlaybackBody`, so the body does not re-enter the queue. The spawn-timeout callback SHALL schedule its kill through the same internal helper, also wrapped through `playbackSerial`.

The `watchdogRespawnInFlight` guard against double-firing the watchdog SHALL be preserved; the queue handles the inter-op race, the flag handles the intra-watchdog double-fire case.

#### Scenario: Duck during watchdog respawn does not surface an IPC-on-closed-socket error

- **WHEN** a watchdog tick fires `performWatchdogRespawn` while playback is `playing`
- **AND** in the same event-loop tick, a queued `duckPlayback` body is mid-`sendIpcCommand` to the mpv IPC socket
- **THEN** the duck body and the watchdog respawn body execute in submission order, one after the other
- **AND** the duck body's IPC call completes (or fails with a normal mpv error) before the watchdog kills `mpvProcess`
- **AND** the resolver log does NOT contain `IPC command failed: write EPIPE` or `IPC command failed: socket closed` attributable to this interleaving

#### Scenario: Watchdog respawn waits for an in-flight pause body

- **WHEN** `pausePlayback` is in flight (its body is past its first await but has not returned)
- **AND** a watchdog tick decides to respawn
- **THEN** the watchdog respawn body waits for the pause body to complete before issuing `killMpv`
- **AND** after both bodies complete, `getState().state` is coherent (either `paused` from the pause body's completion, or `playing` from the respawn's `startPlayback`, depending on submission order) and not stuck mid-transition

#### Scenario: Spawn-to-playing timeout teardown runs through the queue

- **WHEN** `startPlayback` is in flight and the spawn-to-playing `setTimeout` fires (mpv did not reach `playing` within `SPAWN_TO_PLAYING_TIMEOUT_MS`)
- **AND** in the same event-loop tick, a queued `stopPlayback` body has just started
- **THEN** the spawn-timeout's kill-mpv path is queued through `playbackSerial` and waits for the stop body to complete
- **AND** the resolver does not attempt to kill `mpvProcess` while the stop body is using it
- **AND** the resulting state transition surfaces `playback_failed_to_start` only if the start was still in `loading` when the spawn-timeout body actually runs (not based on a stale snapshot)

#### Scenario: Watchdog double-fire is still suppressed

- **WHEN** a second watchdog tick fires while a first watchdog respawn body is queued and not yet complete
- **THEN** the second tick observes `watchdogRespawnInFlight == true` and short-circuits without queuing a second respawn
- **AND** only one respawn body is ever submitted to `playbackSerial` per stall event

#### Scenario: Watchdog respawn of on-demand content resumes where it stalled

- **WHEN** on-demand content is playing and the watchdog decides to respawn with `lastPlaybackTime` of 424 s
- **THEN** the respawned mpv is started with `--start=424`, so the episode continues from the stall point rather than from the top
- **AND** a respawn of live radio HLS carries no start position and rejoins the live edge

### Requirement: Resolver auto-swaps back to live URL near shim EOF

When mpv is playing the shim URL (the user has rewound) and forward playback approaches the snapshot's end, the listener has effectively caught up to wall-clock live. The resolver SHALL observe mpv's `time-pos` and `duration` properties and auto-swap mpv from the shim URL to BBC's master live URL before mpv hits the snapshot's stale edge, so the session continues uninterrupted at live.

This auto-swap fires only when mpv is on the shim URL. Master-URL playback has BBC's natural live HLS sliding window and never hits EOF, so no proactive intervention is needed there.

The auto-swap SHALL fire when:
- mpv's current contentRef URL is the local shim URL (`http://127.0.0.1:<port>/live-shim/<station>.m3u8`)
- AND `(duration - time-pos) < REOPEN_THRESHOLD_S` (configurable, default 45 seconds)

The auto-swap procedure SHALL kill mpv and restart it on BBC's master live URL (the same URL Tier 2 returns for initial live playback). It SHALL execute through `playbackSerial` so it cannot race with caller-initiated mutating operations. The auto-swap SHALL NOT trigger any Piper TTS confirmation — the user did not request it and there is no need to interrupt with audio.

#### Scenario: Auto-swap fires when shim playback catches up to live

- **WHEN** mpv is playing the shim URL after a rewind, and `time-pos` advances such that `(duration - time-pos) < 45 seconds`
- **THEN** the resolver kills mpv and restarts on BBC's master live URL
- **AND** mpv reaches `state: "playing"` on the master URL within seconds
- **AND** no TTS confirmation is spoken
- **AND** the user does NOT need to issue any voice command

#### Scenario: Auto-swap does not fire when the user is rewound mid-snapshot

- **WHEN** mpv is on the shim URL at a position more than 45 seconds behind the snapshot's live edge
- **AND** time-pos advances forward normally
- **THEN** the resolver does NOT trigger an auto-swap
- **AND** the snapshot's forward headroom is sufficient for continued playback

#### Scenario: Auto-swap does not fire on master URL playback

- **WHEN** mpv is playing BBC's master live URL (live mode, never rewound)
- **THEN** the resolver does NOT observe `(duration - time-pos)` for swap purposes
- **AND** the auto-swap path is dormant

#### Scenario: Auto-swap failure is retried once before surfacing as a stall

- **WHEN** the resolver attempts an auto-swap
- **AND** the master-URL playback start fails (network error, BBC 5xx, gluetun drop)
- **AND** the original shim snapshot subsequently reaches EOF (`eof-reached: true`)
- **THEN** the resolver retries the swap one more time
- **AND** if the retry also fails, playback ends in the `error` state: as the existing `playback_stalled_repeatedly` error when the retried start itself fails, or as the ordinary unexpected-exit error when the retried mpv is spawned and then exits on the failed load
- **AND** the `/state` endpoint reports the error so the orchestrator can surface it

### Requirement: BBC live back-to-live routing

When `current_provider == Bbc` AND resolver `GET /state` reports the playing item is live radio AND a `playback_control` action of `back_to_live` is received, the orchestrator SHALL POST `{ "mode": "live_edge" }` to the resolver's `POST /seek` endpoint.

To cover the audible gap during the shim → master URL swap, on the voice path the orchestrator SHALL speak the Piper TTS confirmation ("returning to live") in parallel with the POST so the TTS plays during the mpv kill-and-respawn window. When the resolver responds with `swapped: false` (mpv was already on the master URL, no respawn occurred), the orchestrator MAY suppress or shorten the TTS — implementation may choose either behaviour. The MCP path makes the same POST sequentially and speaks nothing.

If the resolver returns success on the voice path, the outcome's `result` SHALL be `{ "action": "back_to_live", "provider": "bbc", "kind": "live", "swapped": <bool>, "tts": <piper-diagnostic> }`. The Piper TTS speaks "returning to live" in parallel with the POST and the `tts` diagnostic is captured in `result.tts`. Because the TTS has already played, the outcome's `confirmation` field SHALL be `null` for the success path (no duplicate deferred speech). On the MCP path the success envelope is `{ "ok": true, "tool": "playback_control", "result": { "action": "back_to_live", "provider": "bbc", "kind": "live", "swapped": <bool> }, "error": null }`, with no `tts` field. Refusal outcomes (idle, on-demand, Spotify) populate `confirmation` normally as they don't fire parallel TTS.

When the current playing item is NOT live radio (on-demand, current_provider is Spotify, or nothing is playing), the orchestrator SHALL return an `ok: true` graceful-refusal envelope with `result.status == "not_applicable"` and spoken text "nothing to catch up to" (or "nothing's playing" for the idle case).

If resolver `GET /state` returns a network error or timeout, the orchestrator SHALL return an `ok: true` refusal envelope with `result.status == "resolver_unavailable"` and spoken text "Sorry, I can't reach the player right now." — matching the existing convention from the BBC live restart routing requirement.

#### Scenario: Back-to-live while playing BBC live swaps from shim to master URL

- **WHEN** `current_provider == Bbc`
- **AND** the resolver is playing BBC Radio 4 via the shim URL (rewound)
- **AND** the voice tool layer dispatches `PlaybackAction::BackToLive` (the user says "back to live")
- **THEN** the orchestrator POSTs `{ "mode": "live_edge" }` to the resolver's `/seek` endpoint
- **AND** in parallel speaks "returning to live" via Piper TTS so the speech covers the kill+respawn gap
- **AND** the resolver kills mpv and restarts on BBC's master live URL
- **AND** the result is `{ "action": "back_to_live", "provider": "bbc", "kind": "live", "swapped": true, "tts": {...} }`
- **AND** the outcome's `confirmation` is null (the TTS already fired in parallel)
- **AND** when an MCP client instead POSTs `{ "action": "back_to_live" }` to `/mcp/tools/playback_control`, the orchestrator makes the same `/seek` call sequentially with no Piper TTS and returns `{ "ok": true, "tool": "playback_control", "result": { "action": "back_to_live", "provider": "bbc", "kind": "live", "swapped": true }, ... }` with no `tts` field

#### Scenario: Back-to-live on on-demand BBC content returns not_applicable

- **WHEN** `current_provider == Bbc`
- **AND** the resolver `GET /state` reports `kind == "on_demand"` (a podcast or episode)
- **AND** an MCP client POSTs `{ "action": "back_to_live" }`
- **THEN** the orchestrator does NOT call the resolver's `/seek` endpoint
- **AND** the response envelope is `{ "ok": true, ..., "result": { "action": "back_to_live", "status": "not_applicable", "provider": "bbc" }, ... }`
- **AND** the spoken confirmation is "nothing to catch up to"

#### Scenario: Back-to-live while current provider is Spotify returns not_applicable

- **WHEN** `current_provider == Spotify`
- **AND** an MCP client POSTs `{ "action": "back_to_live" }`
- **THEN** the orchestrator does NOT call the resolver or the Spotify Web API
- **AND** the response envelope is `{ "ok": true, ..., "result": { "action": "back_to_live", "status": "not_applicable", "provider": "spotify" }, ... }`
- **AND** the spoken confirmation is "nothing to catch up to"

#### Scenario: Back-to-live with nothing playing

- **WHEN** the resolver `GET /state` reports `state == "idle"` (or `stopped`)
- **AND** an MCP client POSTs `{ "action": "back_to_live" }`
- **THEN** the response envelope is `{ "ok": true, ..., "result": { "action": "back_to_live", "status": "nothing_playing" }, ... }`
- **AND** the spoken confirmation is "nothing's playing"

#### Scenario: Back-to-live when resolver is unreachable

- **WHEN** the resolver `GET /state` returns a network error or timeout
- **AND** an MCP client POSTs `{ "action": "back_to_live" }`
- **THEN** the response envelope is `{ "ok": true, ..., "result": { "action": "back_to_live", "status": "resolver_unavailable" }, ... }`
- **AND** the spoken confirmation is "Sorry, I can't reach the player right now."

### Requirement: Seek pre-check consults seekable-ranges, not demuxer-cache-time

The resolver's seek pre-check (used by the `relative_back_from_live` mode) SHALL determine whether the requested seek target is reachable by consulting mpv's `demuxer-cache-state.seekable-ranges` property, which reflects the manifest's true seekable window. The pre-check SHALL NOT use `demuxer-cache-time`, which only reports the duration of data currently held in the demuxer's RAM cache (and therefore lies about the playlist's reachable range for both live HLS shims and VOD content).

The earliest seekable position is computed as `Math.min(...seekable-ranges.map(r => r.start))`. The maximum reachable backward distance from the current play position is `time-pos - earliest_seekable_start`.

#### Scenario: Pre-check passes for a seek within seekable-ranges

- **WHEN** mpv reports `seekable-ranges: [{ start: 0, end: 21600 }]` and `time-pos: 10800`
- **AND** a client requests a seek of 1800s backward (`relative_back_from_live` with `position_s: 1800`)
- **THEN** the pre-check observes `time-pos - 0 = 10800s` is greater than 1800s
- **AND** the pre-check passes, the seek is issued, and the response reports `ok: true`

#### Scenario: Pre-check refuses a seek beyond seekable-ranges

- **WHEN** mpv reports `seekable-ranges: [{ start: 0, end: 21600 }]` and `time-pos: 100`
- **AND** a client requests a seek of 1800s backward
- **THEN** the pre-check observes `time-pos - 0 = 100s` is less than 1800s
- **AND** the pre-check returns `{ ok: false, error: { kind: "seek_out_of_buffer", buffered_s: 100 } }`
- **AND** no seek IPC command is issued

### Requirement: Voice and MCP playback control share a single provider-routing implementation

The orchestrator SHALL implement provider-aware playback verbs (skip / next, previous, restart, volume up / down, back-to-live) in exactly one module — `crates/radiobox-orchestrator/src/playback_ops/` — that reads `current_provider` from `ServerState` and dispatches internally to the Spotify client or to `resolve::*` (including any `schedule_cache` lookups required for BBC live rewind).

The voice path (`skills/playback_control/*`) and the MCP path (`http/playback.rs`'s `execute_playback_control` + its `dispatch_*_mcp` helpers) SHALL both call into `playback_ops::*` for these verbs, and SHALL NOT re-branch on `current_provider` or re-call `spotify_client.*` / `resolve::*` for skip, restart, volume, or back-to-live themselves. Voice-specific concerns (e.g. the parallel Piper TTS used on `back_to_live`) and MCP-specific concerns (e.g. shaping the result into the MCP envelope) MAY live in their respective adapters, but the provider-routing decision SHALL NOT.

This requirement does not change any externally observable behavior: MCP envelopes, voice `SkillOutcome` shapes, ALSA volume call sites, resolver HTTP calls, Spotify client calls, and `current_provider` write semantics are all preserved.

#### Scenario: Provider-aware verbs route through playback_ops, not direct provider calls

- **WHEN** an operator runs `git grep -nE 'spotify_client\.(next|previous|restart_track)|resolve::(seek|playback_state|schedule)\b' crates/radiobox-orchestrator/src/` excluding the `playback_ops/` directory and `#[cfg(test)]` modules
- **THEN** there are no matches in `crates/radiobox-orchestrator/src/skills/playback_control/{skip,restart,volume,back_to_live}.rs`
- **AND** there are no matches in `crates/radiobox-orchestrator/src/http/playback.rs` for the skip / restart / volume / back-to-live branches of `execute_playback_control`

#### Scenario: Voice skip on Spotify and MCP skip on Spotify produce the same provider call

- **GIVEN** `current_provider == Spotify` and `spotify_client.is_degraded()` returns `None`
- **WHEN** the voice path invokes `PlaybackAction::Next` via the playback_control skill
- **AND** an MCP client POSTs `{ "action": "next" }` to `/mcp/tools/playback_control`
- **THEN** both paths call `spotify_client.next()` exactly once via `playback_ops::skip(SkipDirection::Next)`
- **AND** neither adapter calls `spotify_client.next()` directly

#### Scenario: Voice restart on BBC live and MCP restart on BBC live share the schedule-cache lookup

- **GIVEN** `current_provider == Bbc` and resolver `/state` reports a live `stationId`
- **WHEN** the voice path invokes `PlaybackAction::Restart` via the playback_control skill
- **AND** an MCP client POSTs `{ "action": "restart" }` to `/mcp/tools/playback_control`
- **THEN** both paths perform the schedule-cache lookup, the "today / yesterday fallback" programme resolution, and the `RelativeBackFromLive` seek through a single call to `playback_ops::restart()`
- **AND** the schedule-cache write (on a miss) happens exactly once per call

#### Scenario: Adding a new provider-aware verb only requires editing playback_ops

- **GIVEN** a new provider-aware playback verb is added to `PlaybackControlRequestAction`
- **WHEN** the verb is implemented in `playback_ops::*` and the voice and MCP adapters are updated to call it
- **THEN** no `current_provider` branch is added to either `skills/playback_control/*` or `http/playback.rs` for that verb
- **AND** the provider-routing tests for the verb live next to `playback_ops::*`, not next to the adapters

### Requirement: playback_control supports seek_relative for time-based seeking

The orchestrator's `playback_control` MCP tool SHALL accept an action of `seek_relative` with an integer field `delta_s` (range `[-43200, 43200]`; negative = rewind toward the start, positive = forward toward the end / live edge). The orchestrator SHALL route `seek_relative` through `playback_ops::seek_relative`, which dispatches by `current_provider` and (for BBC) by the resolver's reported `kind`:

- **`current_provider == Bbc` AND on-demand:** POST `{ "delta_s": <delta_s>, "mode": "relative_on_demand" }` to the resolver's `/seek` endpoint.
- **`current_provider == Bbc` AND live AND `delta_s < 0`:** POST `{ "position_s": <-delta_s>, "mode": "relative_back_from_live" }` to `/seek` (reuses existing behaviour).
- **`current_provider == Bbc` AND live AND `delta_s > 0`:** POST `{ "delta_s": <delta_s>, "mode": "relative_within_buffer" }` to `/seek`.
- **`current_provider == Spotify`:** read current position via `GET /v1/me/player/currently-playing`, compute `new_ms = clamp(progress_ms + delta_s*1000, 0, duration_ms - 2000)`, then call `PUT /v1/me/player/seek?position_ms=<new_ms>&device_id=<librespot>`.
- **nothing playing (`current_provider == Idle` OR resolver state `idle`/`stopped`):** return an `ok: true` graceful-refusal envelope with `result.status == "nothing_playing"` and spoken text "nothing's playing to seek".

`delta_s == 0` SHALL return an `ok: true` graceful-refusal envelope with `result.status == "missing_amount"` and spoken text matching the verb family ("rewind how much?" for rewind verbs, "forward how much?" for forward verbs). The orchestrator infers the verb family from the dispatch site (regex path) or from the LLM tool call shape (aggregator path); when both are unavailable, default spoken text SHALL be "by how much?".

`|delta_s| > 43200` (12 hours) SHALL be rejected with the `missing_amount` refusal — values that large are almost always ASR errors.

#### Scenario: seek_relative -300 while playing a BBC podcast at 600s

- **WHEN** the resolver is playing a BBC on-demand episode at `position_s == 600`
- **AND** the orchestrator dispatches `seek_relative` with `delta_s == -300`
- **THEN** the orchestrator POSTs `{ "delta_s": -300, "mode": "relative_on_demand" }` to the resolver's `/seek` endpoint
- **AND** the resolver responds `{ "ok": true, "result": { "position_s": 300, "clamped": null } }`
- **AND** the orchestrator returns an MCP envelope with `result.action == "seek_relative"` and `result.delta_s == -300`
- **AND** the spoken confirmation is "rewound 5 minutes"

#### Scenario: seek_relative +60 while playing a BBC podcast near the end clamps and speaks end phrasing

- **WHEN** the resolver is playing a BBC on-demand episode of duration 1800s at `position_s == 1750`
- **AND** the orchestrator dispatches `seek_relative` with `delta_s == 60`
- **THEN** the orchestrator POSTs `{ "delta_s": 60, "mode": "relative_on_demand" }` to `/seek`
- **AND** the resolver clamps the target to `duration_s - 2 == 1798` and responds `{ "ok": true, "result": { "position_s": 1798, "clamped": "end" } }`
- **AND** the orchestrator returns `result.status == "clamped_end"`
- **AND** the spoken confirmation is "at the end of <episode title>"

#### Scenario: seek_relative -1800 while playing BBC live at live edge swaps to shim

- **WHEN** mpv is on BBC's master live URL (live mode)
- **AND** the orchestrator dispatches `seek_relative` with `delta_s == -1800` (rewind 30 minutes)
- **THEN** the orchestrator POSTs `{ "position_s": 1800, "mode": "relative_back_from_live" }` to `/seek`
- **AND** the resolver kills mpv, restarts on the shim URL, and seeks 1800s back from the new snapshot's live edge (reuses existing `relative_back_from_live` machinery)
- **AND** the spoken confirmation is "rewound 30 minutes"

#### Scenario: seek_relative +60 while playing BBC live at live edge is a polite refusal

- **WHEN** mpv is on BBC's master live URL (live mode)
- **AND** the orchestrator dispatches `seek_relative` with `delta_s == 60`
- **THEN** the orchestrator POSTs `{ "delta_s": 60, "mode": "relative_within_buffer" }` to `/seek`
- **AND** the resolver responds `{ "ok": true, "result": { "status": "at_live_edge" } }` without mutating mpv state
- **AND** the orchestrator returns `result.status == "at_live_edge"`
- **AND** the spoken confirmation is "already at the end"

#### Scenario: seek_relative +600 while playing BBC live in rewound mode crosses the live edge

- **WHEN** mpv is on the BBC shim URL, 300s behind the live edge
- **AND** the orchestrator dispatches `seek_relative` with `delta_s == 600` (forward 10 minutes)
- **THEN** the orchestrator POSTs `{ "delta_s": 600, "mode": "relative_within_buffer" }` to `/seek`
- **AND** the resolver observes that `+600` would land at or past the live edge, kills mpv, and restarts on the master URL
- **AND** the response is `{ "ok": true, "result": { "status": "swapped_to_live" } }`
- **AND** the spoken confirmation is "back at live"

#### Scenario: seek_relative +120 while playing BBC live in rewound mode stays within buffer

- **WHEN** mpv is on the BBC shim URL, 600s behind the live edge
- **AND** the orchestrator dispatches `seek_relative` with `delta_s == 120` (forward 2 minutes)
- **THEN** the orchestrator POSTs `{ "delta_s": 120, "mode": "relative_within_buffer" }` to `/seek`
- **AND** the resolver issues mpv IPC `seek +120 relative` directly with no respawn
- **AND** the response is `{ "ok": true, "result": { "status": "seeked", "position_s": <new> } }`
- **AND** the spoken confirmation is "forward 2 minutes"

#### Scenario: seek_relative -1800 while playing BBC live in rewound mode past the buffer

- **WHEN** mpv is on the BBC shim URL with a seekable range of approximately 600s
- **AND** the orchestrator dispatches `seek_relative` with `delta_s == -1800`
- **THEN** the orchestrator POSTs `{ "position_s": 1800, "mode": "relative_back_from_live" }` to `/seek`
- **AND** the resolver returns `{ "ok": false, "error": { "kind": "seek_out_of_buffer", "buffered_s": <observed> } }` (reuses existing precheck)
- **AND** the orchestrator returns `result.status == "rewind_out_of_buffer"`
- **AND** the spoken confirmation is "can't rewind that far on live radio"

#### Scenario: seek_relative -60 while a Spotify track plays at 90s

- **WHEN** `current_provider == Spotify` and a Spotify track is playing at `progress_ms == 90000`, `duration_ms == 200000`
- **AND** the orchestrator dispatches `seek_relative` with `delta_s == -60`
- **THEN** the orchestrator GETs `/v1/me/player/currently-playing`, reads `progress_ms == 90000` and `item.duration_ms == 200000`
- **AND** PUTs `/v1/me/player/seek?position_ms=30000&device_id=<librespot>`
- **AND** the spoken confirmation is "rewound 1 minute"

#### Scenario: seek_relative +30 while a Spotify track plays near the end clamps

- **WHEN** `current_provider == Spotify` and a Spotify track is playing at `progress_ms == 195000`, `duration_ms == 200000`
- **AND** the orchestrator dispatches `seek_relative` with `delta_s == 30`
- **THEN** the orchestrator clamps `new_ms` to `duration_ms - 2000 == 198000`
- **AND** PUTs `/v1/me/player/seek?position_ms=198000&device_id=<librespot>`
- **AND** the orchestrator returns `result.status == "clamped_end"`
- **AND** the spoken confirmation is "at the end of <track title>"

#### Scenario: seek_relative with delta_s == 0 returns the missing_amount refusal

- **WHEN** the orchestrator receives a `seek_relative` tool call with `delta_s == 0`
- **THEN** the orchestrator does NOT call the resolver or the Spotify API
- **AND** returns `{ "ok": true, "result": { "action": "seek_relative", "status": "missing_amount" } }`
- **AND** the spoken confirmation matches the verb family ("rewind how much?" / "forward how much?" / "by how much?")

#### Scenario: seek_relative with nothing playing returns nothing_playing refusal

- **WHEN** `current_provider == Idle` AND the resolver state is `idle`
- **AND** the orchestrator receives a `seek_relative` tool call with any non-zero `delta_s`
- **THEN** the orchestrator returns `{ "ok": true, "result": { "action": "seek_relative", "status": "nothing_playing" } }`
- **AND** the spoken confirmation is "nothing's playing to seek"

### Requirement: playback_control supports absolute volume set on a 0-10 scale

The orchestrator's `playback_control` handler SHALL accept `action: "volume_set"` with a numeric `level` field in the range `0..=10`. The level SHALL be mapped linearly to a host ALSA percent as `percent = level * 10` (so `0 → 0%`, `7 → 70%`, `10 → 100%`).

The orchestrator SHALL POST `{ "absolute_percent": <percent> }` to the resolver's `POST /volume/host` endpoint. The orchestrator SHALL NOT call the Spotify Web API volume endpoints. The orchestrator SHALL NOT branch on `current_provider` for the routing decision (mirrors the existing `volume_up` / `volume_down` rule); `current_provider` is read only to label the envelope's `provider` field.

On success, the response envelope SHALL be `{ "ok": true, "tool": "playback_control", "result": { "action": "volume_set", "provider": "<bbc|spotify>", "level": <0..=10>, "volume_percent": <0..=100>, "clamped": <bool> }, "error": null }`. The envelope's `confirmation` field SHALL be `null` — the audible mixer change is the confirmation, matching the existing `volume_up` / `volume_down` behaviour. No Piper TTS or canned ack SHALL fire on the success path.

If `level` is outside `0..=10`, the orchestrator SHALL NOT call the resolver. It SHALL return an `ok: true` graceful-refusal envelope with `result.status == "level_out_of_range"`, `result.action == "volume_set"`, and a spoken `confirmation` of "volume goes from zero to ten". This convention matches the existing BBC `next` / `previous` refusal envelopes.

If the resolver returns an error, the orchestrator SHALL return `ok: false` with `error.kind == "playback_failed"` and an `error.message` prefixed `resolver_volume_failed:` — matching the existing `volume_up` / `volume_down` resolver-error path. On the voice path the turn SHALL speak "Sorry, I couldn't adjust the volume."; the MCP path does not speak.

The voice surface SHALL claim the following utterances via regex on the fast path (after wake-phrase strip), with the level captured as both digit forms (`0`–`10`) and word forms (`zero`, `one`, `two`, `three`, `four`, `five`, `six`, `seven`, `eight`, `nine`, `ten`):

- `volume <N>`
- `set volume <N>`
- `set the volume to <N>`
- `volume to <N>`

#### Scenario: Set volume 7 while playing BBC lands at host master 70%

- **WHEN** `current_provider == Bbc`
- **AND** the resolver is currently playing BBC content
- **AND** an MCP client POSTs `{ "action": "volume_set", "level": 7 }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator POSTs `{ "absolute_percent": 70 }` to the resolver's `/volume/host` endpoint
- **AND** the response envelope is `{ "ok": true, "tool": "playback_control", "result": { "action": "volume_set", "provider": "bbc", "level": 7, "volume_percent": 70, "clamped": false }, "error": null }`
- **AND** the envelope's `confirmation` field is null (no TTS fired)

#### Scenario: Set volume 5 while playing Spotify lands at host master 50%

- **WHEN** `current_provider == Spotify`
- **AND** a Spotify session is active on the named device
- **AND** an MCP client POSTs `{ "action": "volume_set", "level": 5 }`
- **THEN** the orchestrator does NOT call the Spotify Web API volume endpoints
- **AND** the orchestrator POSTs `{ "absolute_percent": 50 }` to the resolver's `/volume/host` endpoint
- **AND** the response envelope reports `result.provider == "spotify"`, `result.level == 5`, `result.volume_percent == 50`
- **AND** librespot's Connect-internal volume is unchanged (the orchestrator does not write to librespot)

#### Scenario: Set volume 0 lands at host master 0% (effective mute)

- **WHEN** an MCP client POSTs `{ "action": "volume_set", "level": 0 }`
- **THEN** the orchestrator POSTs `{ "absolute_percent": 0 }` to `/volume/host`
- **AND** the response envelope reports `result.volume_percent == 0`
- **AND** a subsequent `{ "action": "volume_up" }` POSTs `{ "delta_percent": 10 }` and the host master moves to 10% (the existing relative path works unchanged from level 0)

#### Scenario: Set volume 10 lands at host master 100%

- **WHEN** an MCP client POSTs `{ "action": "volume_set", "level": 10 }`
- **THEN** the orchestrator POSTs `{ "absolute_percent": 100 }` to `/volume/host`
- **AND** the response envelope reports `result.volume_percent == 100`

#### Scenario: Voice utterance "set volume 7" routes via regex fast path

- **WHEN** the satellite captures an utterance transcribed as "set volume 7" (after wake-phrase strip)
- **THEN** the voice tool layer parses it to `PlaybackAction::VolumeSet(7)` via regex (no LLM call)
- **AND** dispatch produces an envelope equivalent to the explicit MCP POST above

#### Scenario: Voice utterance "volume seven" (word form) routes identically to "volume 7"

- **WHEN** the satellite captures an utterance transcribed as "volume seven"
- **THEN** the voice tool layer parses it to `PlaybackAction::VolumeSet(7)`
- **AND** dispatch produces the same envelope as the digit form

#### Scenario: Voice utterance "set the volume to 3" parses to level 3

- **WHEN** the satellite captures an utterance transcribed as "set the volume to 3"
- **THEN** the voice tool layer parses it to `PlaybackAction::VolumeSet(3)`

#### Scenario: Voice utterance "play volume 7" with a stray leading "play" sets volume 7

- **WHEN** the satellite captures an utterance transcribed as "play volume 7" (the user said "volume seven"; ASR added a leading "play")
- **THEN** the voice tool layer drops the stray "play" and parses the rest exactly as "volume 7", to `PlaybackAction::VolumeSet(7)` via regex (no LLM call)
- **AND** the resolver receives `{ "absolute_percent": 70 }`
- **AND** "play set volume 7", "play volume up" and "play volume down" are handled the same way, while "play volume 4 by black sabbath" and "play volume one of the proms" are not claimed and fall through to normal routing

#### Scenario: Out-of-range level via MCP returns graceful refusal (JSON only)

- **WHEN** an MCP client POSTs `{ "action": "volume_set", "level": 12 }`
- **THEN** the orchestrator does NOT call the resolver
- **AND** the response envelope is `{ "ok": true, "tool": "playback_control", "result": { "action": "volume_set", "status": "level_out_of_range" }, "error": null }`
- **AND** the MCP envelope does NOT include a `confirmation` field — the MCP `Envelope` struct has no such slot (same convention as the existing BBC `next` MCP refusal path; voice-path callers receive the spoken phrase via `SkillOutcome.confirmation` per the scenario below)

#### Scenario: Out-of-range level via voice surfaces the spoken refusal

- **WHEN** the voice path dispatches `PlaybackAction::VolumeSet(15)` (or any level > 10)
- **THEN** the dispatch returns a `SkillOutcome` with `confirmation` set to a `Confirmation::text` carrying "volume goes from zero to ten"
- **AND** `result.status == "level_out_of_range"` (same JSON shape as the MCP scenario above)
- **AND** the orchestrator does NOT call the resolver

(Note: no utterance reaches this branch through the regex. `(?P<lvl>10|[0-9]|zero|one|two|three|four|five|six|seven|eight|nine|ten)` does not match higher values, so "set volume 15" / "volume eleven" are not claimed and fall through to the LLM aggregator. The voice-path `level > 10` branch is therefore defence-in-depth, exercised by direct dispatch tests rather than end-to-end utterance tests.)

#### Scenario: Resolver volume failure surfaces as ok:false with spoken error

- **WHEN** a `volume_set` with `level == 5` is dispatched
- **AND** the resolver `POST /volume/host` returns HTTP 500
- **THEN** on the MCP path (an MCP client POSTs `{ "action": "volume_set", "level": 5 }`) the response envelope is `{ "ok": false, "tool": "playback_control", "error": { "kind": "playback_failed", "message": "resolver_volume_failed: ..." } }`, matching the MCP `volume_up` / `volume_down` resolver-error path, with no TTS diagnostic (the MCP path does not speak)
- **AND** on the voice path ("set volume 5") the turn fails with an `error.message` prefixed `resolver_volume_failed:`, and Piper speaks "Sorry, I couldn't adjust the volume.", carried as the envelope's TTS diagnostic

### Requirement: A stream swap keeps a paused session paused

When the resolver replaces mpv to swap a live-radio stream (a rewind from the master live URL onto the shim, a "back to live" or forward seek from the shim onto the master URL, the end-of-stream retry on the shim, or the automatic swap back to the master URL near the snapshot edge when a `/pause` lands before it), the replacement SHALL keep the session's pause state. A swap seek on a paused session therefore behaves like an in-stream seek: mpv moves to the target and stays paused. For a paused session, `/seek` SHALL respond once the replacement has loaded, paused, at the target, instead of once mpv reaches `playing` as the "Resolver exposes POST /seek for absolute and live-rewind seeking" requirement describes for a playing session; the wait is bounded, and a replacement still loading at the bound is answered anyway. A `/unpause` sent straight after that response SHALL resume the replacement, even if it has not finished loading.

#### Scenario: A paused rewind from live swaps to the shim and stays paused

- **WHEN** live radio is paused on BBC's master live URL
- **AND** a client POSTs `{ "position_s": 600, "mode": "relative_back_from_live" }` to `/seek`
- **THEN** the resolver restarts mpv on the shim URL at the seek target, and it stays paused
- **AND** the response is a success with `swapped: true`, and `/state` reports `paused`
- **AND** a `/unpause` sent straight after the response resumes playback from the seek target

#### Scenario: A paused back-to-live swaps to the master URL and stays paused

- **WHEN** live radio is paused on the shim URL after a rewind
- **AND** a client POSTs `{ "mode": "live_edge" }` to `/seek`
- **THEN** the resolver restarts mpv on BBC's master live URL, and it stays paused
- **AND** a later `/unpause` resumes playback at the live edge

#### Scenario: The end-of-stream retry on a paused shim keeps it paused

- **WHEN** live radio is paused on the shim URL near the end of its snapshot
- **AND** mpv reports the end of the stream
- **THEN** the resolver restarts mpv on BBC's master live URL, and it stays paused
- **AND** `/state` reports `paused`, and a later `/unpause` resumes playback at the live edge

### Requirement: A voice seek ends with playback playing

A successful seek through the voice skills (`playback_control`: `seek_relative`, `back_to_live`, `restart`) SHALL end with the content playing on the current provider, BBC or Spotify, whether or not it was paused before and whether or not the seek swapped streams. After the seek succeeds, the orchestrator SHALL record that the current provider is playing and SHALL resume it through the same provider-aware path the end of a listen window uses: the Spotify Web API resume for Spotify, the resolver's existing `/unpause` otherwise. A seek that is refused or fails (nothing playing, out of the rewind buffer, already at the live edge, a resolver or Spotify error) SHALL NOT resume and SHALL NOT change the playback intent. A turn superseded by a newer wake (a barge-in during the seek) SHALL NOT record playing or resume: the newer wake has paused playback for its own capture, and its listen window resumes when it ends. When the seek lands on on-demand content while a stall's recovery respawn is booked or held by the wake's pause (mpv gone), the resolver SHALL start that respawn at the seek target rather than at the stall point. Seeks through the MCP playback tools SHALL NOT resume: they move the position and leave pause and a user stop as they were. The resolver's HTTP contract is unchanged.

#### Scenario: Rewinding a paused episode by voice resumes it

- **WHEN** a BBC episode has been paused by the user
- **AND** the user says "rewind 5 minutes"
- **THEN** the resolver seeks the episode back 5 minutes
- **AND** the orchestrator then sends `/unpause`, so the episode plays from the new position

#### Scenario: An in-stream voice seek during the listen window ends playing

- **WHEN** a BBC episode is playing, and the wake has paused it for the listen window
- **AND** the user says "go back 30 seconds"
- **THEN** the resolver seeks within the stream, which keeps mpv paused
- **AND** the orchestrator sends `/unpause` after the seek, so the episode is playing when the turn ends

#### Scenario: A voice seek that lands after a new wake leaves the new wake's pause

- **WHEN** a BBC episode is playing, the wake has paused it, and the user says "go back 30 seconds"
- **AND** the user wakes the box again before the seek returns
- **THEN** the orchestrator does NOT send `/unpause` after the seek, so the episode stays paused while the new command is captured
- **AND** the new wake's listen window sends `/unpause` when it ends

#### Scenario: A voice rewind while a stall's recovery respawn is held plays from the new position

- **WHEN** a BBC episode stalled, its mpv exited, and the recovery respawn is booked
- **AND** the wake's `/pause` holds that respawn and the user says "go back 30 seconds"
- **THEN** the resolver accepts the seek and moves the held respawn's start 30 seconds back
- **AND** the orchestrator's `/unpause` after the seek runs the respawn, so the episode plays from 30 seconds before the stall point

#### Scenario: Back to live from a paused rewind ends playing

- **WHEN** live radio has been rewound onto the shim URL and then paused
- **AND** the user says "back to live"
- **THEN** the resolver swaps to BBC's master live URL and the replacement stays paused
- **AND** the orchestrator then sends `/unpause`, so live audio plays

#### Scenario: A voice seek on Spotify during the listen window ends playing

- **WHEN** Spotify is playing, and the wake has paused it for the listen window
- **AND** the user says "go back 30 seconds"
- **THEN** the orchestrator seeks Spotify and then resumes it through the Spotify Web API
- **AND** Spotify is playing when the turn ends, and the resolver receives no `/unpause`

#### Scenario: A refused seek does not resume

- **WHEN** a BBC episode has been paused by the user
- **AND** the user asks for a seek the resolver refuses (for example a rewind past the start of the rewind buffer on live radio)
- **THEN** the orchestrator does NOT send `/unpause`
- **AND** the content stays paused

#### Scenario: An MCP seek leaves pause alone

- **WHEN** a BBC episode has been paused by the user
- **AND** an MCP client seeks it through the playback tools
- **THEN** the resolver seeks the episode and it stays paused
- **AND** the orchestrator sends no `/unpause` and the user stop is kept

