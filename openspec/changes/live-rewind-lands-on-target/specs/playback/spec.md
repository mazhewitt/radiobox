# playback spec delta: live rewind lands on its target

## MODIFIED Requirements

### Requirement: Resolver exposes POST /seek for absolute and live-rewind seeking

The resolver SHALL expose `POST /seek` accepting a JSON body of five shapes:

- `{ "position_s": integer }` — absolute seek (used for on-demand restart). Equivalent to mpv IPC `seek <position_s> absolute`. The `position_s` SHALL be in `[0, duration_s]`; values outside the range SHALL clamp to the nearest valid position.
- `{ "position_s": integer, "mode": "relative_back_from_live" }` — for live HLS streams, seek backwards by `position_s` seconds from the live edge. Behaviour depends on which URL mpv is currently playing:
  - **mpv is on BBC's master live URL** (live mode): the resolver SHALL kill mpv and restart it on the local shim URL (`/live-shim/<station>.m3u8`) **positioned `position_s` before the end of the new snapshot at open time** (mpv `--start=-<max(1, position_s)>`; a `position_s` beyond the snapshot lands on its oldest point). The placement SHALL be at least 1 s, because mpv reads `--start=-0` as the snapshot's *start*, its oldest point; a live `restart` in a programme's first second sends `position_s: 0`. Where playback lands SHALL NOT depend on how quickly mpv reports the new manifest's duration: a slow manifest fetch delays the start, it never moves it. The resolver SHALL wait a bounded time (5 s) for mpv to report the snapshot's duration and respond `{ "ok": true, "rewound_s": min(position_s, duration), "swapped": true }`; when no duration has been reported by then it SHALL still respond `ok: true`, with `rewound_s = position_s`, because mpv applies the start position whenever the manifest loads. If the shim replacement cannot be spawned, the response SHALL be `{ "ok": false, "error": { "kind": "internal", "message": <reason> } }` with HTTP 200, and `/state` SHALL settle as for any failed replacement. This swap SHALL NOT leave mpv playing the shim from any position other than the requested one (an unpositioned shim opens at its oldest point, ~6 h behind live).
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

`error.kind == "seek_out_of_buffer"` is reserved for a target outside the seekable window. Any other failure that the resolver answers with HTTP 200 and `ok: false` SHALL carry `error.kind == "internal"` and a `message`; clients SHALL NOT read it as out-of-buffer (see "A failed live seek is reported as a failure, not as out of buffer").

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
- **THEN** the resolver kills mpv and restarts it on the local shim URL (`/live-shim/bbc_radio_fourfm.m3u8`) with `--start=-1800`, so it opens 1800s back from the new snapshot's live edge
- **AND** no seek IPC is needed to land the target
- **AND** the response is `{ "ok": true, "rewound_s": 1800, "swapped": true }` with HTTP 200
- **AND** the audible gap covers the mpv kill-and-respawn (orchestrator covers with TTS "restarting the programme")

#### Scenario: Rewind from live lands on the target when the shim manifest is slow

- **WHEN** mpv is playing BBC Radio 4's master live URL at 16:45
- **AND** a client POSTs `{ "position_s": 300, "mode": "relative_back_from_live" }` to `/seek`
- **AND** the shim manifest takes longer than the 5 s duration wait to load (the 2026-11-03 prod case)
- **THEN** mpv is spawned on the shim URL with `--start=-300`
- **AND** the response is `{ "ok": true, "rewound_s": 300, "swapped": true }` with HTTP 200
- **AND** when the manifest loads, playback starts 300s behind the snapshot's end, never at its oldest point (~6 h back, e.g. Woman's Hour at 10:45)

#### Scenario: A zero-length rewind from live never lands on the oldest point

- **WHEN** mpv is playing BBC's master live URL
- **AND** a client POSTs `{ "position_s": 0, "mode": "relative_back_from_live" }` (e.g. a live restart in the programme's first second)
- **THEN** mpv is spawned on the shim URL with `--start=-1`, never `--start=-0`
- **AND** the response is `{ "ok": true, "rewound_s": 0, "swapped": true }`

#### Scenario: Rewind from live when the shim replacement cannot be spawned

- **WHEN** mpv is playing BBC's master live URL
- **AND** a client POSTs `{ "position_s": 300, "mode": "relative_back_from_live" }` to `/seek`
- **AND** the shim replacement fails to spawn
- **THEN** the response is `{ "ok": false, "error": { "kind": "internal", "message": <reason> } }` with HTTP 200
- **AND** `error.kind` is NOT `seek_out_of_buffer`
- **AND** `/state` settles to `error` instead of reporting the killed master stream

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

### Requirement: Resolver auto-swaps back to live URL near shim EOF

When mpv is playing the shim URL (the user has rewound) and forward playback approaches the snapshot's end, the listener has effectively caught up to wall-clock live. The resolver SHALL observe mpv's `time-pos` and `duration` properties and auto-swap mpv from the shim URL to BBC's master live URL before mpv hits the snapshot's stale edge, so the session continues uninterrupted at live.

This auto-swap fires only when mpv is on the shim URL. Master-URL playback has BBC's natural live HLS sliding window and never hits EOF, so no proactive intervention is needed there.

The auto-swap SHALL fire when:
- mpv's current contentRef URL is the local shim URL (`http://127.0.0.1:<port>/live-shim/<station>.m3u8`)
- AND `(duration - time-pos)` is under the shim's **end zone**

The end zone of a shim spawned `placed_s` seconds before its snapshot's end (`--start=-<placed_s>`: a rewind's `position_s`, or a respawn's lag) SHALL be `min(REOPEN_THRESHOLD_S, max(5, floor(placed_s / 4)))`, where `REOPEN_THRESHOLD_S` is configurable (default 45 seconds). A placement of 4 × `REOPEN_THRESHOLD_S` (3 min) or more keeps the full threshold. A shorter rewind gets a smaller zone, so the auto-swap fires only after the listener has heard most of the rewound audio, never on placement (except a rewind under ~5 s). Without the shrink, "rewind 30 seconds" landed inside the 45 s zone and swapped straight back to live. A shim with no known placement uses `REOPEN_THRESHOLD_S`.

The auto-swap procedure SHALL kill mpv and restart it on BBC's master live URL (the same URL Tier 2 returns for initial live playback). It SHALL execute through `playbackSerial` so it cannot race with caller-initiated mutating operations. The auto-swap SHALL NOT trigger any Piper TTS confirmation — the user did not request it and there is no need to interrupt with audio.

#### Scenario: Auto-swap fires when shim playback catches up to live

- **WHEN** mpv is playing the shim URL after a rewind, and `time-pos` advances such that `(duration - time-pos)` falls under the shim's end zone (45 s for a rewind of 3 minutes or more)
- **THEN** the resolver kills mpv and restarts on BBC's master live URL
- **AND** mpv reaches `state: "playing"` on the master URL within seconds
- **AND** no TTS confirmation is spoken
- **AND** the user does NOT need to issue any voice command

#### Scenario: A short rewind plays before the auto-swap

- **WHEN** mpv is playing BBC Radio 4's master live URL
- **AND** the user rewinds 30 seconds (the shim is spawned with `--start=-30`, so its end zone is `max(5, floor(30 / 4))` = 7 s)
- **THEN** the resolver does NOT auto-swap on placement (`duration - time-pos` = 30 s)
- **AND** the rewound audio plays until `(duration - time-pos) < 7 seconds`
- **AND** only then does the resolver auto-swap to BBC's master live URL

#### Scenario: A rewind of 3 minutes or more keeps the full end zone

- **WHEN** the user rewinds 180 seconds or more from live
- **THEN** the shim's end zone is `REOPEN_THRESHOLD_S` (45 s), and the auto-swap fires once `(duration - time-pos) < 45 seconds`

#### Scenario: A very short rewind gets the 5 s minimum end zone

- **WHEN** the user rewinds 8 seconds from live (`floor(8 / 4)` = 2, so the zone is 5 s)
- **THEN** the auto-swap fires once `(duration - time-pos) < 5 seconds`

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

## ADDED Requirements

### Requirement: A failed live seek is reported as a failure, not as out of buffer

Every `playback_control` action that drives the resolver's `POST /seek` (`restart`, `seek_relative`, `back_to_live`) SHALL map an HTTP 200 `{ "ok": false }` response to the `rewind_out_of_buffer` refusal ("can't rewind that far on live radio") ONLY when `error.kind == "seek_out_of_buffer"`. Any other `ok: false` response (`error.kind == "internal"`, an unknown kind, or no kind) SHALL be handled as a resolver seek failure. For `seek_relative` and live-radio `restart`, the result SHALL be `ok: false` with an error message prefixed `resolver_seek_failed:`, spoken as "Sorry, I couldn't seek right now." (`seek_relative`) or "Sorry, I couldn't restart that." (`restart`). On-demand `restart` keeps its `seek_failed` refusal ("couldn't restart"), and `back_to_live` keeps its `seek_failed` refusal ("Sorry, I couldn't get back to live."); in both, the resolver's message SHALL be logged. The orchestrator SHALL NOT tell the user a rewind is out of range when the resolver failed for another reason.

#### Scenario: seek_relative rewind on live radio when the resolver's shim swap fails

- **WHEN** `current_provider == Bbc` and the resolver is playing BBC Radio 4 live
- **AND** the user says "rewind 5 minutes" (`seek_relative`, `delta_s == -300`)
- **AND** the resolver answers `/seek` with HTTP 200 `{ "ok": false, "error": { "kind": "internal", "message": "..." } }`
- **THEN** the orchestrator does NOT return `result.status == "rewind_out_of_buffer"`
- **AND** the outcome is a failure whose message starts `resolver_seek_failed:`
- **AND** the spoken text is "Sorry, I couldn't seek right now."

#### Scenario: restart on live radio when the resolver's shim swap fails

- **WHEN** `current_provider == Bbc` and the resolver is playing BBC live radio
- **AND** an MCP client POSTs `{ "action": "restart" }`, and the schedule lookup succeeds
- **AND** the resolver answers `/seek` with HTTP 200 `{ "ok": false, "error": { "kind": "internal", "message": "..." } }`
- **THEN** the orchestrator does NOT return `result.status == "rewind_out_of_buffer"`
- **AND** the outcome is a failure whose message starts `resolver_seek_failed:`

#### Scenario: seek_out_of_buffer still maps to the out-of-buffer refusal

- **WHEN** the resolver answers `/seek` with HTTP 200 `{ "ok": false, "error": { "kind": "seek_out_of_buffer", "buffered_s": 1800 } }`
- **THEN** `restart` and `seek_relative` return `result.status == "rewind_out_of_buffer"`, spoken "can't rewind that far on live radio"

### Requirement: A respawned rewind shim keeps the listener's lag behind live

When the resolver respawns mpv on the shim URL, it SHALL position the new shim at the listener's current **lag** behind live. A respawn here means a stall respawn by the playback watchdog, or a zone reroute that moves the session to another sink, paused or playing. The respawn spawns with `--start=-<lag>`, where `lag = (duration - time-pos) + seconds since the current shim was spawned`. While the current shim has not yet reported `duration` and `time-pos`, its placement (`--start` seconds) stands in for `duration - time-pos`.

The lag is measured from the live edge, not from the snapshot's end, because a respawn opens a NEW snapshot whose end is about now. The lag stays constant while playing at 1×, and grows by every second nobody heard: paused, stalled, loading, or the respawn's own settle.

The resolver SHALL NOT respawn the shim without a start position, and the placement is at least 1 s (see `POST /seek`). An unpositioned shim opens at its oldest point, about 6 hours behind live. A respawn of live radio on BBC's master URL still carries no start position and rejoins the live edge (unchanged).

#### Scenario: A stall while rewound resumes at the same lag

- **WHEN** the listener rewound 600 s and is playing the shim, 600 s behind live
- **AND** playback stalls for `S` seconds and the watchdog respawns mpv
- **THEN** the respawn is on the same shim URL with `--start=-<600 + S>` (about)
- **AND** playback resumes where it stalled, not at the snapshot's oldest point

#### Scenario: A zone switch while rewound keeps the position

- **WHEN** the listener is on the shim 600 s behind live, playing or paused
- **AND** the user switches the speaker to the living room
- **THEN** the shim is respawned on the living-room sink with `--start=-<lag>`, where lag ≈ 600 s plus the time since that shim was spawned
- **AND** a paused session stays paused (row G) at that position
