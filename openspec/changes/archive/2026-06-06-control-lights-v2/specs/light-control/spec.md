## REMOVED Requirements

### Requirement: Binary on/off is the only supported zone state

**Reason**: Superseded by colour/white/scene control. Replaced by the ADDED requirement "Zone state supports on/off, colour, white tone, and scene".

## MODIFIED Requirements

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

## ADDED Requirements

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
