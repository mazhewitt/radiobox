# light-control Specification

## Purpose
TBD - created by archiving change control-lights-skill. Update Purpose after archive.
## Requirements
### Requirement: Zones are addressable by spoken aliases

The orchestrator SHALL maintain a configured set of named lighting zones (e.g. `kitchen`, `balcony`). Each zone SHALL have one or more `spoken_aliases` — the phrases the user may say to refer to it. Alias matching SHALL be case-insensitive and tolerant of leading articles (`the kitchen` matches `kitchen`).

#### Scenario: Configured zone is recognised by its primary name
- **WHEN** the user says "turn the kitchen lights on" and `kitchen` is a configured zone
- **THEN** the skill resolves the target zone to `kitchen`

#### Scenario: Configured zone is recognised by an alias
- **WHEN** the user says "turn the outside lights off" and `balcony` is a configured zone with alias `outside`
- **THEN** the skill resolves the target zone to `balcony`

#### Scenario: Unknown zone is not claimed
- **WHEN** the user says "turn the garage lights on" and `garage` is NOT a configured zone or alias
- **THEN** the skill does NOT claim the utterance and routing falls through to the aggregator

### Requirement: Binary on/off is the only supported zone state

The skill SHALL accept exactly two spoken state words for the MVP scope: `on` and `off`. Synonyms (`up`, `down`, `bright`, `dim`, percentages, scenes) SHALL NOT be recognised. The skill SHALL NOT claim utterances that do not parse to a binary state.

#### Scenario: "on" maps to set(true)
- **WHEN** the user says "kitchen lights on"
- **THEN** the skill invokes `LightZone::set(true)` on the kitchen zone

#### Scenario: "off" maps to set(false)
- **WHEN** the user says "kitchen lights off"
- **THEN** the skill invokes `LightZone::set(false)` on the kitchen zone

#### Scenario: Brightness/scene utterance is not claimed
- **WHEN** the user says "kitchen lights to fifty percent"
- **THEN** the skill does NOT claim the utterance and routing falls through to the aggregator

### Requirement: Multi-device zones fan out concurrently

A zone backed by N devices (e.g. a Shelly zone with multiple relays) SHALL dispatch the `set` operation to all N devices concurrently — not serially. The zone-level operation SHALL complete when all per-device calls have returned (success or error), within the zone's configured timeout.

#### Scenario: Two Shelly relays in one zone receive the command in parallel
- **WHEN** the kitchen zone has two Shelly devices and the user says "kitchen lights on"
- **THEN** both Shelly HTTP RPC calls are issued concurrently and the zone operation completes within `max(call_latency)`, not `sum(call_latency)`

### Requirement: Zone success is reported when at least one device succeeds

For a multi-device zone, the zone-level operation SHALL be reported as successful when one or more constituent device calls succeeded. The zone-level operation SHALL be reported as failed only when ALL constituent device calls failed (error or timeout). Partial-failure cases (some succeeded, some failed) SHALL be logged at warning level with per-device detail for operational visibility but SHALL NOT change the user-facing outcome.

#### Scenario: Two-of-three Shelly relays succeed
- **WHEN** a zone has three Shelly devices, two succeed, and one returns an error
- **THEN** the zone-level result is success and the orchestrator speaks the success confirmation
- **AND** the orchestrator emits a warning log entry naming the failed device

#### Scenario: All devices in a zone fail
- **WHEN** every device in a zone returns an error or times out
- **THEN** the zone-level result is failure and the orchestrator speaks the failure confirmation

### Requirement: Successful zone commands receive a spoken confirmation naming the zone and state

On a successful zone-level on/off command, the orchestrator SHALL speak `"{zone} lights {state}"` (for example, `"kitchen lights on"` or `"balcony lights off"`). The confirmation SHALL use the canonical zone name as configured, not the alias the user spoke. The confirmation SHALL be synthesised via the existing Piper TTS service.

#### Scenario: Kitchen on
- **WHEN** the user says "turn the kitchen lights on" and the operation succeeds
- **THEN** the orchestrator speaks "kitchen lights on" via Piper

#### Scenario: Balcony off using an alias
- **WHEN** the user says "outside lights off" (`outside` is an alias for `balcony`) and the operation succeeds
- **THEN** the orchestrator speaks "balcony lights off" via Piper (canonical zone name, not the alias)

### Requirement: Failed zone commands receive a spoken failure response naming the zone

When a zone-level command fails (no device in the zone succeeded), the orchestrator SHALL speak `"{zone} lights aren't responding"` via Piper. The orchestrator SHALL NOT speak the success template when the zone-level result is failure.

#### Scenario: All kitchen relays unreachable
- **WHEN** the user says "kitchen lights on" and every Shelly device in the kitchen zone times out
- **THEN** the orchestrator speaks "kitchen lights aren't responding"

### Requirement: Light control runs over local LAN only

All HTTP calls to Shelly devices and the Hue Bridge SHALL be made directly to LAN addresses. Calls SHALL NOT be routed through the gluetun VPN namespace. Calls SHALL NOT depend on any cloud service (Shelly Cloud, Hue Remote, manufacturer APIs).

#### Scenario: Internet outage does not break local lighting
- **WHEN** the orchestrator's upstream internet is unavailable but the LAN is up
- **THEN** light control commands still complete successfully against local Shelly and Hue endpoints

### Requirement: Shelly backend uses Gen1 HTTP relay endpoint

The `ShellyZone` backend SHALL issue `GET /relay/<channel>?turn=on` or `?turn=off` to each configured device. The backend SHALL use a per-device HTTP timeout consistent with LAN latency (default: 1500 ms). The backend SHALL target the Gen1 endpoint shape (the deployed kitchen relays are `SHSW-1` running firmware 1.14.0). The backend SHALL NOT issue Gen2 `/rpc/Switch.Set` calls.

#### Scenario: On command to a Gen1 Shelly device
- **WHEN** the zone calls `set(true)` on a Shelly device configured with `ip: 192.168.2.197, channel: 0`
- **THEN** the backend GETs `http://192.168.2.197/relay/0?turn=on`

#### Scenario: Off command to a Gen1 Shelly device
- **WHEN** the zone calls `set(false)` on a Shelly device configured with `ip: 192.168.2.38, channel: 0`
- **THEN** the backend GETs `http://192.168.2.38/relay/0?turn=off`

### Requirement: Hue backend uses Bridge REST v2 grouped_light

The `HueZone` backend SHALL issue `PUT /clip/v2/resource/grouped_light/<id>` to the configured Hue Bridge IP with a JSON body containing `{"on": {"on": <bool>}}`. The request SHALL include the `hue-application-key` header set from the persisted Hue app_key. The backend SHALL use HTTPS and SHALL skip TLS certificate validation (the bridge presents a self-signed certificate).

#### Scenario: Off command to a Hue group
- **WHEN** the balcony zone calls `set(false)` and its `grouped_light` UUID has been resolved
- **THEN** the backend PUTs to `https://<bridge_ip>/clip/v2/resource/grouped_light/<group_id>` with body `{"on": {"on": false}}` and header `hue-application-key: <app_key>`

### Requirement: Hue zones are configured by name, not by UUID

A Hue zone's YAML configuration SHALL identify the target group by its human-readable name — the name the user assigned in the Hue app to a room or zone. The configuration SHALL NOT contain a Hue group UUID. The orchestrator SHALL resolve each configured name to the corresponding `grouped_light` UUID at startup by querying the Hue Bridge's `/clip/v2/resource/room` and `/clip/v2/resource/zone` endpoints.

Name matching SHALL be case-insensitive and SHALL trim surrounding whitespace. A name that resolves to multiple groups (rooms and zones with the same name) SHALL be a startup error naming the conflict.

#### Scenario: YAML names "Balcony", bridge has a room called "Balcony"
- **WHEN** the orchestrator starts with a Hue zone configured as `{ name: "Balcony" }` and the bridge has a room named "Balcony" with `grouped_light` UUID `abc-123`
- **THEN** the `HueZone` is constructed with `group_id = "abc-123"` and is ready to dispatch commands

#### Scenario: Configured name does not exist on the bridge
- **WHEN** the orchestrator starts with a Hue zone configured as `{ name: "Garden" }` and the bridge has no room or zone with that name
- **THEN** the orchestrator fails startup with an error naming the missing group and listing the names actually present on the bridge

#### Scenario: Same name resolves to both a room and a zone
- **WHEN** the orchestrator starts with a Hue zone named "Living" and the bridge has both a room and a zone called "Living"
- **THEN** the orchestrator fails startup with an error explaining the ambiguity and instructing the user to rename one in the Hue app

### Requirement: Hue group-name resolution is cached on disk

After a successful startup-time resolution, the orchestrator SHALL persist the name → UUID map to disk alongside the Hue app_key (default `/var/lib/radiobox/hue-groups.json`, overridable). On subsequent startup, if the Bridge is reachable, the orchestrator SHALL refresh the cache from the live Bridge response. If the Bridge is unreachable at startup, the orchestrator SHALL load the cached map and start successfully, logging a warning that the cache is stale until the Bridge recovers.

#### Scenario: Bridge unreachable at startup, cache present
- **WHEN** the Hue Bridge is unreachable at orchestrator startup and a cache file exists from a prior successful resolution
- **THEN** the orchestrator starts successfully using the cached UUIDs and logs a warning

#### Scenario: Bridge unreachable at startup, no cache
- **WHEN** the Hue Bridge is unreachable and no cache file is present
- **THEN** the orchestrator fails startup with an error naming the Bridge address and pointing at the pairing tool

### Requirement: Hue app_key is persisted as a JSON file at a configurable path

The Hue Bridge application key SHALL be stored as a JSON file at a path configurable via the `RADIOBOX_HUE_APP_KEY_PATH` environment variable, defaulting to `/var/lib/radiobox/hue-app-key.json`. The file SHALL contain at least `app_key` (string) and `bridge_ip` (string) fields. The orchestrator SHALL read this file at startup and SHALL fail startup with a clear error if Hue zones are configured but the file is missing or unparseable.

#### Scenario: Missing app_key file with Hue zones configured
- **WHEN** the orchestrator starts with at least one Hue zone in its config and no readable file at `RADIOBOX_HUE_APP_KEY_PATH`
- **THEN** the orchestrator fails startup with an error naming the expected path and pointing at the pairing tool

#### Scenario: No Hue zones, no app_key file
- **WHEN** the orchestrator starts with no Hue zones configured and no app_key file present
- **THEN** the orchestrator starts successfully and the Hue backend is not initialised

### Requirement: A one-shot pairing tool mints the Hue app_key

A standalone binary (`radiobox-hue-pair`, also invocable via `make pair-hue`) SHALL discover or accept a Hue Bridge IP, prompt the user to press the bridge's link button, poll the bridge for confirmation, and on success persist `{app_key, bridge_ip}` to the configured app_key path. The tool SHALL surface a countdown and a clear error if the link button is not pressed within 30 seconds.

#### Scenario: Successful pairing
- **WHEN** the user runs the pairing tool, presses the bridge's link button within the timeout
- **THEN** the tool writes the minted app_key and bridge IP to the configured path with file permissions readable by the orchestrator process

#### Scenario: Link button not pressed in time
- **WHEN** the user runs the pairing tool but does not press the link button within 30 seconds
- **THEN** the tool exits non-zero with a message instructing the user to retry

