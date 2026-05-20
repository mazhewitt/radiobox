## MODIFIED Requirements

### Requirement: Resolver exposes POST /seek for absolute and live-rewind seeking

The resolver SHALL expose `POST /seek` accepting a JSON body of three shapes:

- `{ "position_s": integer }` — absolute seek (used for on-demand restart). Equivalent to mpv IPC `seek <position_s> absolute`. The `position_s` SHALL be in `[0, duration_s]`; values outside the range SHALL clamp to the nearest valid position.
- `{ "position_s": integer, "mode": "relative_back_from_live" }` — for live HLS streams, seek backwards by `position_s` seconds from the live edge. Behaviour depends on which URL mpv is currently playing:
  - **mpv is on BBC's master live URL** (live mode): the resolver SHALL kill mpv, restart it on the local shim URL (`/live-shim/<station>.m3u8`), wait for mpv to reach `playing` on the new manifest, then issue `seek <new_duration - position_s> absolute`. The resolver SHALL respond once mpv reports `playing` post-seek.
  - **mpv is already on the shim URL** (rewound mode): the resolver SHALL issue an mpv IPC `seek -<position_s> relative` directly, with no respawn. The resolver SHALL pre-check the seek target against `demuxer-cache-state.seekable-ranges` (NOT `demuxer-cache-time`). If the target falls outside the seekable window, the response SHALL be `{ "ok": false, "error": { "kind": "seek_out_of_buffer", "buffered_s": <earliest-seekable-distance-from-now> } }` without attempting the seek.
- `{ "mode": "live_edge" }` — return to the current wall-clock live edge.
  - **mpv is on the shim URL** (rewound): the resolver SHALL kill mpv and restart it on BBC's master live URL. Response is `{ "ok": true, "mode": "live_edge", "swapped": true }` once mpv reaches `playing` on the master URL.
  - **mpv is already on the master live URL**: the resolver SHALL NOT kill or respawn mpv. Response is `{ "ok": true, "mode": "live_edge", "swapped": false }` (no-op).
  - **no live-radio session active** (state `idle`/`stopped`, or current content is not live): response is HTTP 409 with `{ "ok": false, "error": { "kind": "no_active_live_playback" } }`.

`POST /seek` SHALL execute through `playbackSerial` so it cannot race with concurrent `/pause`/`/duck`/`/stop` operations. The mode-swap branches (relative_back_from_live on master URL → shim URL, and live_edge on shim URL → master URL) share the same kill+restart machinery used by the auto-swap (see "Resolver auto-swaps back to live URL near shim EOF" requirement).

`POST /seek` SHALL NOT spawn a new mpv process via the absolute mode. If no mpv is currently playing (state `idle`/`stopped`) and the mode is not `live_edge`, the response SHALL be HTTP 409 with an error envelope.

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

- **WHEN** mpv is already playing the shim URL (a prior rewind landed it there) with a seekable range of approximately 6 hours
- **AND** a client POSTs `{ "position_s": 600, "mode": "relative_back_from_live" }` to `/seek`
- **THEN** the resolver reads `demuxer-cache-state.seekable-ranges` and confirms 600s is within the seekable window
- **AND** the resolver issues mpv IPC `seek -600 relative` with no respawn
- **AND** the response is `{ "ok": true, "rewound_s": 600, "swapped": false }` with HTTP 200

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

## ADDED Requirements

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
- **AND** if the retry also fails, the existing `playback_stalled_repeatedly` error surfaces per the existing watchdog requirement
- **AND** the `/state` endpoint reports the error so the orchestrator can surface it

### Requirement: BBC live back-to-live routing

When `current_provider == Bbc` AND resolver `GET /state` reports the playing item is live radio AND a `playback_control` action of `back_to_live` is received, the orchestrator SHALL POST `{ "mode": "live_edge" }` to the resolver's `POST /seek` endpoint.

To cover the audible gap during the shim → master URL swap, the orchestrator SHALL speak the Piper TTS confirmation ("returning to live") in parallel with the POST so the TTS plays during the mpv kill-and-respawn window. When the resolver responds with `swapped: false` (mpv was already on the master URL, no respawn occurred), the orchestrator MAY suppress or shorten the TTS — implementation may choose either behaviour.

If the resolver returns success, the response envelope SHALL be `{ "ok": true, "tool": "playback_control", "result": { "action": "back_to_live", "provider": "bbc", "kind": "live", "swapped": <bool>, "tts": <piper-diagnostic> }, "error": null }`. The Piper TTS speaks "returning to live" in parallel with the POST and the `tts` diagnostic is captured in `result.tts`. Because the TTS has already played, the envelope's `confirmation` field SHALL be `null` for the success path (no duplicate deferred speech). Refusal envelopes (idle, on-demand, Spotify) populate `confirmation` normally as they don't fire parallel TTS.

When the current playing item is NOT live radio (on-demand, current_provider is Spotify, or nothing is playing), the orchestrator SHALL return an `ok: true` graceful-refusal envelope with `result.status == "not_applicable"` and spoken text "nothing to catch up to" (or "nothing's playing" for the idle case).

If resolver `GET /state` returns a network error or timeout, the orchestrator SHALL return an `ok: true` refusal envelope with `result.status == "resolver_unavailable"` and spoken text "Sorry, I can't reach the player right now." — matching the existing convention from the BBC live restart routing requirement.

#### Scenario: Back-to-live while playing BBC live swaps from shim to master URL

- **WHEN** `current_provider == Bbc`
- **AND** the resolver is playing BBC Radio 4 via the shim URL (rewound)
- **AND** an MCP client POSTs `{ "action": "back_to_live" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator POSTs `{ "mode": "live_edge" }` to the resolver's `/seek` endpoint
- **AND** in parallel speaks "returning to live" via Piper TTS so the speech covers the kill+respawn gap
- **AND** the resolver kills mpv and restarts on BBC's master live URL
- **AND** the response envelope is `{ "ok": true, "tool": "playback_control", "result": { "action": "back_to_live", "provider": "bbc", "kind": "live", "swapped": true, "tts": {...} }, ... }`
- **AND** the envelope's `confirmation` field is null (the TTS already fired in parallel)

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
