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

The `HueZone` backend SHALL issue `PUT /clip/v2/resource/grouped_light/<id>` to the configured Hue Bridge IP with a JSON body that always contains `{"on": {"on": <bool>}}` and MAY additionally contain `{"color": {"xy": {"x": <f>, "y": <f>}}}`, `{"color_temperature": {"mirek": <int>}}`, and/or `{"dimming": {"brightness": <0-100>}}` as resolved from the spoken command. The request SHALL include the `hue-application-key` header set from the persisted Hue app_key. The backend SHALL use HTTPS and SHALL skip TLS certificate validation (the bridge presents a self-signed certificate).

#### Scenario: Off command to a Hue group
- **WHEN** the balcony zone is turned off and its `grouped_light` UUID has been resolved
- **THEN** the backend PUTs to `https://<bridge_ip>/clip/v2/resource/grouped_light/<group_id>` with body `{"on": {"on": false}}` and header `hue-application-key: <app_key>`

#### Scenario: Named-colour command carries on + color + dimming
- **WHEN** the balcony zone is set to "sea green" (resolved to xy with brightness 50)
- **THEN** the backend PUTs a body containing `{"on": {"on": true}}`, the resolved `color.xy`, and `dimming.brightness: 50` in one request

#### Scenario: White-tone command carries on + color_temperature + dimming
- **WHEN** the balcony zone is set to "candlelight" (resolved to mirek 500, brightness 20)
- **THEN** the backend PUTs a body containing `{"on": {"on": true}}`, `color_temperature.mirek: 500`, and `dimming.brightness: 20`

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

After a successful startup-time resolution, the orchestrator SHALL persist the name → UUID map to disk alongside the Hue app_key (default `/var/lib/radiobox/hue-groups.json`, overridable). On subsequent startup, if the Bridge is reachable, the orchestrator SHALL refresh the cache from the live Bridge response. If the Bridge is unreachable at startup, the orchestrator SHALL load the cached map and start successfully, logging a warning that the cache is stale until the Bridge recovers. If the Bridge is unreachable at startup AND no cache file is present, the orchestrator SHALL NOT abort startup: it SHALL skip all Hue zones, log a warning naming the Bridge address and pointing at the pairing tool, and continue to bind its HTTP listener so non-Hue skills remain available. The orchestrator SHALL re-attempt Hue group discovery on a periodic schedule so a Hue-disabled boot self-heals once the Bridge returns, without an operator restart.

#### Scenario: Bridge unreachable at startup, cache present
- **WHEN** the Hue Bridge is unreachable at orchestrator startup and a cache file exists from a prior successful resolution
- **THEN** the orchestrator starts successfully using the cached UUIDs and logs a warning

#### Scenario: Bridge unreachable at startup, no cache
- **WHEN** the Hue Bridge is unreachable at orchestrator startup and no cache file is present
- **THEN** the orchestrator starts successfully with Hue zones disabled, logs a warning naming the Bridge and the pairing tool, and binds its HTTP listener
- **AND** a later periodic discovery succeeds once the Bridge is reachable and the Hue zones become active without a restart

#### Scenario: Bridge reachable but app_key rejected (4xx) at startup
- **WHEN** the Hue Bridge responds 4xx (auth error) during startup discovery
- **THEN** the orchestrator treats this as fatal misconfiguration and aborts startup pointing at the pairing tool

### Requirement: Hue app_key is persisted as a JSON file at a configurable path

The Hue Bridge application key SHALL be stored as a JSON file at a path configurable via the `RADIOBOX_HUE_APP_KEY_PATH` environment variable, defaulting to `/var/lib/radiobox/hue-app-key.json`. The file SHALL contain at least `app_key` (string) and `bridge_ip` (string) fields. The orchestrator SHALL read this file at startup and SHALL log a warning and skip the Hue zones (other backends are unaffected) if Hue zones are configured but the file is missing or unparseable, rather than failing startup.

#### Scenario: Missing app_key file with Hue zones configured
- **WHEN** the orchestrator starts with at least one Hue zone in its config and no readable file at `RADIOBOX_HUE_APP_KEY_PATH`
- **THEN** the orchestrator starts successfully with the Hue zones skipped, logging a warning that names the expected path and points at the pairing tool
- **AND** zones on other backends (e.g. Shelly) remain registered and controllable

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

### Requirement: Zone state supports on/off, colour, white tone, and scene

The skill SHALL accept the binary state words `on` and `off`, AND SHALL accept a free-form colour/white/scene `<description>` supplied after a "set the {zone} lights to …" form. A `<description>` SHALL resolve to a concrete Hue target state through exactly one of three resolution categories (named colour, white spectrum, scene preset — see the colour-resolution requirements). The skill SHALL NOT claim a "set … to {description}" utterance whose description resolves to none of the three categories; such utterances fall through to the aggregator.

A `<description>` command SHALL imply the zone is turned on: the resulting Hue request SHALL carry `on: true` together with the resolved colour/temperature/brightness so a zone that is currently off is switched on in a single operation.

#### Scenario: "on" maps to set(true)
- **WHEN** the user says "kitchen lights on"
- **THEN** the skill turns the kitchen zone on

#### Scenario: "off" maps to set(false)
- **WHEN** the user says "kitchen lights off"
- **THEN** the skill turns the kitchen zone off

#### Scenario: Colour description is claimed and implies on
- **WHEN** the user says "set the balcony lights to sea green" and the balcony zone is currently off
- **THEN** the skill claims the utterance and issues a single Hue command that sets the zone on with the resolved sea-green colour

#### Scenario: Unresolvable description is not claimed
- **WHEN** the user says "set the balcony lights to banana milkshape" and the description matches no named colour, white tone, or scene
- **THEN** the skill does NOT claim the utterance and routing falls through to the aggregator

### Requirement: Named colours resolve via the W3C dictionary to Hue xy

A `<description>` that matches a W3C/CSS named colour SHALL resolve to that colour's fixed sRGB hex, converted to a Hue CIE `xy` coordinate (sRGB → linear RGB → XYZ → xy, using the gamut conversion the Hue API documents). Brightness SHALL default to 50% unless the command supplies a brightness modifier, with a per-colour perceived-intensity adjustment applied to perceptually-dim colours (e.g. violet) so they read at a comparable apparent level. Resolution SHALL be deterministic — the colour value SHALL come from the dictionary/conversion, never from the language model.

#### Scenario: Sea green resolves to its hex and default brightness
- **WHEN** the user sets a Hue zone to "sea green"
- **THEN** the resolved state is the xy for `#2E8B57` at brightness 50%

#### Scenario: Perceptually-dim colour gets an intensity adjustment
- **WHEN** the user sets a Hue zone to "violet" (`#EE82EE`)
- **THEN** the resolved state is the xy for violet at the adjusted brightness (≈40%), not the flat 50% default

### Requirement: White-tone descriptions resolve to colour temperature

A `<description>` that names a quality of white light SHALL resolve to a `color_temperature` mirek value and a default brightness, rather than to an xy colour.

#### Scenario: Candlelight resolves to warm mirek
- **WHEN** the user sets a Hue zone to "candlelight"
- **THEN** the resolved state is mirek ≈500 (~2000 K) at brightness ≈20%

#### Scenario: Moonlight resolves to cooler mirek
- **WHEN** the user sets a Hue zone to "moonlight"
- **THEN** the resolved state is mirek ≈250 (~4000 K) at brightness ≈35%

### Requirement: Scene descriptions resolve to a preset combination

A `<description>` naming an abstract atmosphere/scene SHALL resolve to a preset combining brightness with colour temperature or colour. A scene MAY specify a dynamic effect (e.g. a colour-transition loop) rather than a single static state.

#### Scenario: Dim evening resolves to a low warm preset
- **WHEN** the user sets a Hue zone to "dim evening"
- **THEN** the resolved state is mirek ≈400 (~2500 K) at brightness ≈10%

#### Scenario: Party mode resolves to a dynamic loop
- **WHEN** the user sets a Hue zone to "party mode"
- **THEN** the resolved state is a colour-transition loop at brightness ≈80%

### Requirement: Verbose and conflicting descriptions resolve to canonical slots

The parser SHALL trim conversational filler from a `<description>` down to the colour/white/scene and brightness slots it can resolve. When a description contains conflicting cues, the parser SHALL prioritise the colour/white noun over a contradicting adjective. The spoken confirmation SHALL report the canonical resolved description, not the raw utterance.

#### Scenario: Verbose input is trimmed to canonical slots
- **WHEN** the user says "set the balcony lights to really bright warm white because we are eating"
- **THEN** the resolved state is warm white (mirek ≈370) at high brightness (≈85%)
- **AND** the confirmation says "Setting the balcony lights to bright warm white."

#### Scenario: Conflicting cues resolve in favour of the colour noun
- **WHEN** the user says "set the balcony lights to cold amber" (cold implies low mirek, amber implies a warm colour)
- **THEN** the parser selects amber
- **AND** the confirmation says "Setting the balcony lights to amber."

### Requirement: Colour and scene commands receive a fixed spoken confirmation

On a successful colour/white/scene command, the orchestrator SHALL speak `"Setting the {zone} lights to {canonical-description}."` via Piper, using the canonical zone name (not the spoken alias) and the canonical resolved description (not the raw utterance). This confirmation syntax applies to colour/scene commands; the existing on/off confirmation (`"{zone} lights {state}"`) is unchanged.

#### Scenario: Colour command confirmation
- **WHEN** the user sets the balcony zone (via any alias) to "sea green" and the command succeeds
- **THEN** the orchestrator speaks "Setting the balcony lights to sea green." via Piper

### Requirement: Colour commands on non-colour backends are politely refused

When a colour/white/scene command targets a zone whose backend cannot change colour (e.g. a Shelly relay zone), the orchestrator SHALL NOT change the zone's state — it SHALL NOT turn the zone on or off as a side effect — and SHALL speak that the zone cannot change colour. On/off commands on such a backend are unaffected.

#### Scenario: Colour command to a Shelly zone refuses without side effects
- **WHEN** the user says "set the kitchen lights to purple" and the kitchen zone is a Shelly relay backend
- **THEN** the orchestrator leaves the kitchen relays untouched and speaks that the kitchen lights can't change colour

#### Scenario: On/off still works on the same Shelly zone
- **WHEN** the user says "kitchen lights on" on the same Shelly zone
- **THEN** the relay is turned on as before

### Requirement: All Hue rooms are configurable as zones with a discovery helper

The skill SHALL support configuring any number of Hue rooms/zones as voice-addressable zones via explicit per-zone YAML (the default posture — the orchestrator SHALL NOT auto-expose every bridge group). Each configured Hue zone SHALL carry a lowercase canonical name (used in spoken confirmations) and optional spoken aliases. A discovery helper (`make list-hue-zones`) SHALL emit a paste-ready YAML skeleton for the rooms/zones the bridge currently exposes.

#### Scenario: A newly-configured Hue room is voice-addressable
- **WHEN** the operator adds a `study` Hue zone (canonical name `study`, aliases `the study`) to the config and redeploys
- **THEN** "study lights off" resolves to the study zone and speaks the canonical name "study"

#### Scenario: Discovery helper emits a YAML skeleton
- **WHEN** the operator runs `make list-hue-zones` against a reachable bridge
- **THEN** the tool prints a YAML zone skeleton (canonical name, bridge name, backend, empty aliases) for each room/zone the bridge exposes

### Requirement: Near-miss room names resolve to the closest configured zone via the LLM

When a spoken room name is not an exact configured alias, the regex claim path SHALL NOT claim (existing behaviour) and the utterance SHALL fall through to the LLM path (picker overlay or aggregator). On that path the orchestrator SHALL present the live set of configured zone canonical names to the LLM and instruct it to map the spoken room to the closest configured zone. The LLM SHALL emit a configured canonical zone name, which the orchestrator resolves with its existing strict `find_by_canonical` lookup. The spoken confirmation, which already names the resolved zone, is the user-facing safety net for a wrong snap; no separate confirmation turn is added.

The snap is best-guess: a spoken room with no exact configured match is mapped to the nearest configured zone rather than refused. If the LLM nonetheless emits a name that is not a configured zone, the orchestrator surfaces its existing UnknownEntity failure (a clean spoken error), never a wrong action.

#### Scenario: Spoken room synonym snaps to the configured zone

- **WHEN** the user says "turn the sitting room lights on", `sitting room` is not a configured alias, and `living room` is a configured zone
- **THEN** the regex path does not claim and the utterance reaches the LLM path
- **AND** the LLM is given the configured zone names and maps the room to `living room`
- **AND** the orchestrator dispatches the on command to the `living room` zone
- **AND** the spoken confirmation names `living room`

#### Scenario: LLM-emitted zone is still validated strictly

- **WHEN** the LLM emits a `zone` value that is not a configured canonical zone name
- **THEN** the orchestrator returns its existing UnknownEntity failure and dispatches no command

### Requirement: Spoken colour names resolve to the full W3C named-colour set deterministically

The colour resolver SHALL accept the complete W3C / CSS Color-4 named-colour set, resolved deterministically (no LLM) from the spoken text. It SHALL match the LONGEST run of adjacent spoken words that names a colour, so a qualified name resolves to its own distinct shade and the qualifier is never dropped — "light cyan" resolves to light cyan (#E0FFFF), NOT to "cyan"; "pale turquoise" resolves to pale turquoise, NOT "turquoise". A small set of household-spoken non-CSS colours (e.g. "amber") and ASR homophones (e.g. "see green" → sea green) SHALL also resolve. The sRGB→CIE-xy conversion is unchanged.

#### Scenario: Qualified W3C colour name keeps its qualifier

- **WHEN** the user says "set the play area lights to light cyan"
- **THEN** the resolver matches the two-word name "light cyan" (not the bare "cyan")
- **AND** the zone is set to light cyan (#E0FFFF), a distinct shade from cyan
- **AND** the spoken confirmation names "light cyan"

#### Scenario: Non-CSS household colour still resolves

- **WHEN** the user names a colour outside the CSS set that is in the household extras (e.g. "amber")
- **THEN** the resolver resolves it deterministically to its configured shade

### Requirement: Near-miss colour words normalise to the known vocabulary on a best-effort basis via the LLM

When a spoken colour, white tone, or scene is not an entry in the orchestrator's curated vocabulary, the regex claim path SHALL NOT claim and the utterance SHALL fall through to the LLM path. On that path the orchestrator SHALL present the known colour / white-tone / scene vocabulary (derived from the colour-resolution tables, not a hand-maintained copy) to the LLM and instruct it to map the colour the user named to the closest entry in that vocabulary. When the LLM emits a `description` drawn from the vocabulary, the orchestrator resolves it deterministically with its existing `colour::resolve`.

Colour normalisation is **best-effort**: the LLM (gemma-e4b) reliably maps common colour words (e.g. "banana" → "yellow") but does not reliably map the exotic long tail (measured non-deterministic on words such as "aubergine"/"ruby"/"rose"). When the LLM does NOT produce an in-vocabulary entry, the orchestrator SHALL surface its existing spoken refusal (`colour::resolve` returns `None` → a clean "don't know the colour" message) and SHALL dispatch no command — never a wrong colour. The colour-resolution math and the curated table are unchanged; only the best-effort mapping of an unknown colour word to a known vocabulary entry is delegated to the LLM.

#### Scenario: Common colour word normalises to an in-vocabulary colour

- **WHEN** the user says "set the balcony lights to banana" and `banana` is not a vocabulary entry
- **THEN** the regex path does not claim and the utterance reaches the LLM path
- **AND** the LLM is given the known colour vocabulary and maps `banana` to an in-vocabulary colour such as `yellow`
- **AND** `colour::resolve` resolves the mapped colour deterministically
- **AND** the spoken confirmation names the resolved in-vocabulary colour

#### Scenario: Un-normalised colour word degrades to a safe spoken refusal

- **WHEN** the LLM does not map the spoken colour to an in-vocabulary entry and emits the user's original word as `description`
- **THEN** `colour::resolve` returns `None` and the orchestrator surfaces its existing UnknownEntity spoken refusal
- **AND** no command is dispatched to the zone (no wrong colour is applied)

#### Scenario: Colour vocabulary presented to the LLM matches the resolution tables

- **WHEN** the colour vocabulary is assembled for the LLM tool schema
- **THEN** every name it contains is resolvable by `colour::resolve`

