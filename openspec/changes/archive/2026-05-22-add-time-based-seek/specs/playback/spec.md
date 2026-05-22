## ADDED Requirements

### Requirement: playback_control supports seek_relative for time-based seeking

The orchestrator's `playback_control` MCP tool SHALL accept an action of `seek_relative` with an integer field `delta_s` (range `[-43200, 43200]`; negative = rewind toward the start, positive = forward toward the end / live edge). The orchestrator SHALL route `seek_relative` through `playback_ops::seek_relative`, which dispatches by `current_provider` and (for BBC) by the resolver's reported `kind`:

- **`current_provider == Bbc` AND on-demand:** POST `{ "delta_s": <delta_s>, "mode": "relative_on_demand" }` to the resolver's `/seek` endpoint.
- **`current_provider == Bbc` AND live AND `delta_s < 0`:** POST `{ "position_s": <-delta_s>, "mode": "relative_back_from_live" }` to `/seek` (reuses existing behaviour).
- **`current_provider == Bbc` AND live AND `delta_s > 0`:** POST `{ "delta_s": <delta_s>, "mode": "relative_within_buffer" }` to `/seek`.
- **`current_provider == Spotify`:** read current position via `GET /v1/me/player`, compute `new_ms = clamp(progress_ms + delta_s*1000, 0, duration_ms - 2000)`, then call `PUT /v1/me/player/seek?position_ms=<new_ms>&device_id=<librespot>`.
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
- **THEN** the orchestrator GETs `/v1/me/player`, reads `progress_ms == 90000`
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

## MODIFIED Requirements

### Requirement: Resolver exposes POST /seek for absolute and live-rewind seeking

The resolver SHALL expose `POST /seek` accepting a JSON body of five shapes:

- `{ "position_s": integer }` — absolute seek (used for on-demand restart). Equivalent to mpv IPC `seek <position_s> absolute`. The `position_s` SHALL be in `[0, duration_s]`; values outside the range SHALL clamp to the nearest valid position.
- `{ "position_s": integer, "mode": "relative_back_from_live" }` — for live HLS streams, seek backwards by `position_s` seconds from the live edge. Behaviour depends on which URL mpv is currently playing:
  - **mpv is on BBC's master live URL** (live mode): the resolver SHALL kill mpv, restart it on the local shim URL (`/live-shim/<station>.m3u8`), wait for mpv to reach `playing` on the new manifest, then issue `seek <new_duration - position_s> absolute`. The resolver SHALL respond once mpv reports `playing` post-seek.
  - **mpv is already on the shim URL** (rewound mode): the resolver SHALL issue an mpv IPC `seek -<position_s> relative` directly, with no respawn. The resolver SHALL pre-check the seek target against `demuxer-cache-state.seekable-ranges` (NOT `demuxer-cache-time`). If the target falls outside the seekable window, the response SHALL be `{ "ok": false, "error": { "kind": "seek_out_of_buffer", "buffered_s": <earliest-seekable-distance-from-now> } }` without attempting the seek.
- `{ "mode": "live_edge" }` — return to the current wall-clock live edge.
  - **mpv is on the shim URL** (rewound): the resolver SHALL kill mpv and restart it on BBC's master live URL. Response is `{ "ok": true, "mode": "live_edge", "swapped": true }` once mpv reaches `playing` on the master URL.
  - **mpv is already on the master live URL**: the resolver SHALL NOT kill or respawn mpv. Response is `{ "ok": true, "mode": "live_edge", "swapped": false }` (no-op).
  - **no live-radio session active** (state `idle`/`stopped`, or current content is not live): response is HTTP 409 with `{ "ok": false, "error": { "kind": "no_active_live_playback" } }`.
- `{ "delta_s": integer, "mode": "relative_on_demand" }` — for finite-duration on-demand content, the resolver SHALL read mpv's current `time-pos`, compute `target = clamp(time-pos + delta_s, 0, duration_s - 2)`, and issue `seek <target> absolute`. The response SHALL be `{ "ok": true, "result": { "position_s": <target>, "clamped": "begin"|"end"|null } }` where `clamped` is `"begin"` if `time-pos + delta_s < 0`, `"end"` if `time-pos + delta_s >= duration_s`, else `null`. If the current playing item is live (not on-demand), the response SHALL be HTTP 409 with `{ "ok": false, "error": { "kind": "wrong_kind", "expected": "on_demand" } }`.
- `{ "delta_s": integer, "mode": "relative_within_buffer" }` — for live HLS streams, branches by mpv's current URL:
  - **mpv is on the master live URL**: `delta_s < 0` SHALL be treated equivalently to `{ "position_s": -delta_s, "mode": "relative_back_from_live" }` (kill+restart on shim). `delta_s >= 0` SHALL respond `{ "ok": true, "result": { "status": "at_live_edge" } }` without mutating mpv state.
  - **mpv is on the shim URL**: the resolver SHALL read `demuxer-cache-state.seekable-ranges` and:
    - if `delta_s < 0` and the target is within the seekable window, issue `seek <delta_s> relative` and respond `{ "ok": true, "result": { "status": "seeked", "position_s": <new> } }`;
    - if `delta_s < 0` and the target is outside the seekable window, respond `{ "ok": false, "error": { "kind": "seek_out_of_buffer", "buffered_s": <observed> } }` without mutating mpv state;
    - if `delta_s >= 0` and `time-pos + delta_s` is strictly less than the live-edge position, issue `seek <delta_s> relative` and respond `{ "ok": true, "result": { "status": "seeked", "position_s": <new> } }`;
    - if `delta_s >= 0` and `time-pos + delta_s` is at or past the live-edge position, kill mpv and restart it on the master URL (reuses the `live_edge` machinery), and respond `{ "ok": true, "result": { "status": "swapped_to_live" } }` once mpv reaches `playing` on the master URL.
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

#### Scenario: POST /seek with relative_on_demand moves on-demand position by signed delta

- **WHEN** mpv is playing an on-demand BBC episode at `time-pos == 600`, `duration_s == 1800`
- **AND** a client POSTs `{ "delta_s": -300, "mode": "relative_on_demand" }` to `/seek`
- **THEN** the resolver computes `target = clamp(300, 0, 1798) == 300`
- **AND** issues mpv IPC `seek 300 absolute`
- **AND** the response is `{ "ok": true, "result": { "position_s": 300, "clamped": null } }`

#### Scenario: POST /seek with relative_on_demand clamps at end and signals clamped="end"

- **WHEN** mpv is playing an on-demand BBC episode at `time-pos == 1750`, `duration_s == 1800`
- **AND** a client POSTs `{ "delta_s": 120, "mode": "relative_on_demand" }` to `/seek`
- **THEN** the resolver computes `target = clamp(1870, 0, 1798) == 1798`
- **AND** issues mpv IPC `seek 1798 absolute`
- **AND** the response is `{ "ok": true, "result": { "position_s": 1798, "clamped": "end" } }`

#### Scenario: POST /seek with relative_on_demand clamps at begin and signals clamped="begin"

- **WHEN** mpv is playing an on-demand BBC episode at `time-pos == 60`
- **AND** a client POSTs `{ "delta_s": -300, "mode": "relative_on_demand" }` to `/seek`
- **THEN** the resolver computes `target = clamp(-240, 0, duration_s - 2) == 0`
- **AND** issues mpv IPC `seek 0 absolute`
- **AND** the response is `{ "ok": true, "result": { "position_s": 0, "clamped": "begin" } }`

#### Scenario: POST /seek with relative_on_demand on a live session returns wrong_kind

- **WHEN** mpv is playing a BBC live URL (master or shim)
- **AND** a client POSTs `{ "delta_s": -300, "mode": "relative_on_demand" }` to `/seek`
- **THEN** the response is HTTP 409 with `{ "ok": false, "error": { "kind": "wrong_kind", "expected": "on_demand" } }`
- **AND** no mpv state is mutated

#### Scenario: POST /seek with relative_within_buffer forward inside the buffer is a pure seek

- **WHEN** mpv is on the BBC shim URL, 600s behind the snapshot's live edge
- **AND** a client POSTs `{ "delta_s": 120, "mode": "relative_within_buffer" }` to `/seek`
- **THEN** the resolver issues mpv IPC `seek +120 relative`
- **AND** the response is `{ "ok": true, "result": { "status": "seeked", "position_s": <new> } }`
- **AND** mpv remains on the shim URL (no respawn)

#### Scenario: POST /seek with relative_within_buffer forward across the live edge swaps to master

- **WHEN** mpv is on the BBC shim URL, 300s behind the snapshot's live edge
- **AND** a client POSTs `{ "delta_s": 600, "mode": "relative_within_buffer" }` to `/seek`
- **THEN** the resolver observes that the target is at or past the live edge
- **AND** kills mpv and restarts on the master URL (reuses the `live_edge` machinery)
- **AND** the response is `{ "ok": true, "result": { "status": "swapped_to_live" } }` once mpv reaches `playing` on the master URL

#### Scenario: POST /seek with relative_within_buffer forward on master URL is at_live_edge

- **WHEN** mpv is on the BBC master live URL
- **AND** a client POSTs `{ "delta_s": 60, "mode": "relative_within_buffer" }` to `/seek`
- **THEN** the resolver does NOT mutate mpv state
- **AND** the response is `{ "ok": true, "result": { "status": "at_live_edge" } }`

#### Scenario: POST /seek with relative_within_buffer negative on shim path reuses rewind precheck

- **WHEN** mpv is on the BBC shim URL with a seekable range of approximately 600s
- **AND** a client POSTs `{ "delta_s": -300, "mode": "relative_within_buffer" }` to `/seek`
- **THEN** the resolver reads `demuxer-cache-state.seekable-ranges`, confirms 300s is within the window
- **AND** issues mpv IPC `seek -300 relative`
- **AND** the response is `{ "ok": true, "result": { "status": "seeked", "position_s": <new> } }`

#### Scenario: POST /seek with relative_within_buffer negative past the rewind window

- **WHEN** mpv is on the BBC shim URL with a seekable range of approximately 600s
- **AND** a client POSTs `{ "delta_s": -1800, "mode": "relative_within_buffer" }` to `/seek`
- **THEN** the resolver reads `demuxer-cache-state.seekable-ranges`, observes the earliest seekable distance is below 1800s
- **AND** the response is `{ "ok": false, "error": { "kind": "seek_out_of_buffer", "buffered_s": <observed> } }`
- **AND** mpv playback continues uninterrupted

#### Scenario: POST /seek with relative_within_buffer when nothing live is playing

- **WHEN** the resolver state is `idle`, or the current playing item is an on-demand episode, or the current provider is Spotify
- **AND** a client POSTs `{ "delta_s": 60, "mode": "relative_within_buffer" }` to `/seek`
- **THEN** the response is HTTP 409 with `{ "ok": false, "error": { "kind": "no_active_live_playback" } }`
