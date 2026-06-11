## RENAMED Requirements

- FROM: `### Requirement: Resolver exposes POST /volume/host for host ALSA mixer control`
- TO: `### Requirement: Resolver exposes POST /volume/host for zone-aware speaker volume control`

## MODIFIED Requirements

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
