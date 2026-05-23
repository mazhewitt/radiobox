## ADDED Requirements

### Requirement: playback_control supports absolute volume set on a 0-10 scale

The orchestrator's `playback_control` handler SHALL accept `action: "volume_set"` with a numeric `level` field in the range `0..=10`. The level SHALL be mapped linearly to a host ALSA percent as `percent = level * 10` (so `0 → 0%`, `7 → 70%`, `10 → 100%`).

The orchestrator SHALL POST `{ "absolute_percent": <percent> }` to the resolver's `POST /volume/host` endpoint. The orchestrator SHALL NOT call the Spotify Web API volume endpoints. The orchestrator SHALL NOT branch on `current_provider` for the routing decision (mirrors the existing `volume_up` / `volume_down` rule); `current_provider` is read only to label the envelope's `provider` field.

On success, the response envelope SHALL be `{ "ok": true, "tool": "playback_control", "result": { "action": "volume_set", "provider": "<bbc|spotify>", "level": <0..=10>, "volume_percent": <0..=100>, "clamped": <bool> }, "error": null }`. The envelope's `confirmation` field SHALL be `null` — the audible mixer change is the confirmation, matching the existing `volume_up` / `volume_down` behaviour. No Piper TTS or canned ack SHALL fire on the success path.

If `level` is outside `0..=10`, the orchestrator SHALL NOT call the resolver. It SHALL return an `ok: true` graceful-refusal envelope with `result.status == "level_out_of_range"`, `result.action == "volume_set"`, and a spoken `confirmation` of "volume goes from zero to ten". This convention matches the existing BBC `next` / `previous` refusal envelopes.

If the resolver returns an error, the orchestrator SHALL return `ok: false` with `error.kind == "resolver_volume_failed"` and a spoken error of "Sorry, I couldn't adjust the volume." — matching the existing `volume_up` / `volume_down` resolver-error path.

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

#### Scenario: Out-of-range level via MCP returns graceful refusal (JSON only)

- **WHEN** an MCP client POSTs `{ "action": "volume_set", "level": 12 }`
- **THEN** the orchestrator does NOT call the resolver
- **AND** the response envelope is `{ "ok": true, "tool": "playback_control", "result": { "action": "volume_set", "status": "level_out_of_range" }, "error": null }`
- **AND** the MCP envelope does NOT include a `confirmation` field — the MCP `Envelope` struct has no such slot (same convention as the existing BBC `next` MCP refusal path; voice-path callers receive the spoken phrase via `SkillOutcome.confirmation` per the scenario below)

#### Scenario: Out-of-range level via voice surfaces the spoken refusal

- **WHEN** the satellite captures an utterance transcribed as "set volume 15" (or any level > 10)
- **THEN** the voice tool layer parses it to `PlaybackAction::VolumeSet(15)` via regex
- **AND** the dispatch returns a `SkillOutcome` with `confirmation` set to a `Confirmation::text` carrying "volume goes from zero to ten"
- **AND** `result.status == "level_out_of_range"` (same JSON shape as the MCP scenario above)
- **AND** the orchestrator does NOT call the resolver

(Note: voice utterances cannot actually produce `level > 10` because the regex `(?P<lvl>10|[0-9]|zero|one|two|three|four|five|six|seven|eight|nine|ten)` won't match higher values — the `volume eleven` / `volume 11` cases fall through to the LLM aggregator. The voice-path `level > 10` branch is therefore defence-in-depth, exercised by direct dispatch tests rather than end-to-end utterance tests.)

#### Scenario: Resolver volume failure surfaces as ok:false with spoken error

- **WHEN** an MCP client POSTs `{ "action": "volume_set", "level": 5 }`
- **AND** the resolver `POST /volume/host` returns HTTP 500
- **THEN** the response envelope is `{ "ok": false, "tool": "playback_control", "error": { "kind": "resolver_volume_failed", ... } }`
- **AND** the envelope carries a Piper TTS diagnostic for "Sorry, I couldn't adjust the volume."

## MODIFIED Requirements

### Requirement: Resolver exposes POST /volume/host for host ALSA mixer control

The resolver SHALL expose `POST /volume/host` accepting one of two JSON body shapes:

- `{ "delta_percent": integer }` — signed integer in `[-100, 100]`. The resolver SHALL adjust the host ALSA `Master` mixer (or the device-configured mixer name) by the supplied delta via `amixer sset Master <N>%+` or `<N>%-`, clamping the post-adjustment value to `[0, 100]`.
- `{ "absolute_percent": integer }` — integer in `[0, 100]`. The resolver SHALL set the host ALSA `Master` mixer to the supplied value via `amixer sset Master <N>%`. Values outside the range SHALL clamp to the nearest valid bound; the response SHALL report `clamped: true` when clamping occurred.

The resolver SHALL reject bodies that contain both fields, or neither field, with HTTP 400 and an error envelope.

The response SHALL be `{ "volume_percent": integer, "clamped": boolean }` on success, or an HTTP 5xx with an error envelope on failure. `volume_percent` is the observed post-adjustment host master percentage.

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

#### Scenario: POST /volume/host with absolute_percent 70 sets host master to 70

- **WHEN** the host ALSA Master mixer is currently at 30%
- **AND** a client POSTs `{ "absolute_percent": 70 }` to the resolver's `/volume/host`
- **THEN** the resolver invokes `amixer sset Master 70%`
- **AND** the response is `{ "volume_percent": 70, "clamped": false }` with HTTP 200

#### Scenario: POST /volume/host with absolute_percent 0 sets host master to 0

- **WHEN** a client POSTs `{ "absolute_percent": 0 }` to `/volume/host`
- **THEN** the resolver invokes `amixer sset Master 0%`
- **AND** the response is `{ "volume_percent": 0, "clamped": false }` with HTTP 200

#### Scenario: POST /volume/host with absolute_percent 150 is rejected with 400

- **WHEN** a client POSTs `{ "absolute_percent": 150 }` to `/volume/host`
- **THEN** the resolver responds HTTP 400 (Fastify schema rejection on `maximum: 100`)
- **AND** the host ALSA Master mixer is unchanged

(The `setHostVolumeAbsolute` function clamps internally as defence-in-depth, but values outside `[0, 100]` are caller errors — the route validates them before invoking the function. Contrast with `delta_percent`, where the resolver clamps at the mixer level because a relative delta can legitimately push past 0/100 given the current value.)

#### Scenario: POST /volume/host with both delta_percent and absolute_percent is rejected

- **WHEN** a client POSTs `{ "delta_percent": 10, "absolute_percent": 70 }` to `/volume/host`
- **THEN** the resolver responds HTTP 400 with an error envelope
- **AND** the host ALSA Master mixer is unchanged

#### Scenario: POST /volume/host with neither delta_percent nor absolute_percent is rejected

- **WHEN** a client POSTs `{}` to `/volume/host`
- **THEN** the resolver responds HTTP 400 with an error envelope
- **AND** the host ALSA Master mixer is unchanged

#### Scenario: POST /volume/host does not modify mpv volume

- **WHEN** mpv is playing BBC content with mpv `volume` property at 70 (post-restore default)
- **AND** a client POSTs `{ "delta_percent": -10 }` to `/volume/host`
- **THEN** the host ALSA Master mixer drops by 10
- **AND** mpv's `volume` property is still 70
