## ADDED Requirements

### Requirement: ControlLightsSkill claims via regex on `lights|lamp` + on/off + known zone

The `ControlLightsSkill` SHALL implement `claim` as a case-insensitive, word-bounded regex match requiring all three of:

1. The token `lights` (or `light`, or `lamp`) appears in the utterance.
2. The token `on` or `off` appears in the utterance.
3. A configured zone name or alias appears in the utterance.

If any of the three is absent, the skill SHALL NOT claim the utterance. Synonyms for state (`bright`, `dim`, brightness percentages, scene names) SHALL NOT trigger a claim — only literal `on` / `off`.

The skill SHALL be registered with `claims_via_regex: true` in the skill registry.

#### Scenario: Canonical on phrasing claims
- **WHEN** the user says "turn the kitchen lights on"
- **THEN** `ControlLightsSkill::claim` returns a populated `Claim` resolving to the kitchen zone with state `on`

#### Scenario: Canonical off phrasing claims
- **WHEN** the user says "balcony lights off"
- **THEN** `ControlLightsSkill::claim` returns a populated `Claim` resolving to the balcony zone with state `off`

#### Scenario: Missing zone does not claim
- **WHEN** the user says "turn off the lights" with no zone named
- **THEN** `ControlLightsSkill::claim` returns `None` and routing falls through to the aggregator

#### Scenario: Missing state does not claim
- **WHEN** the user says "kitchen lights"
- **THEN** `ControlLightsSkill::claim` returns `None`

#### Scenario: Brightness phrasing does not claim
- **WHEN** the user says "kitchen lights to fifty percent"
- **THEN** `ControlLightsSkill::claim` returns `None`

### Requirement: ControlLightsSkill is also picker-advertised and exposed as an aggregator tool

The `ControlLightsSkill` SHALL be present in the picker prompt's option set AND SHALL be registered as a tool in the aggregator. This ensures degraded-ASR turns that the regex misses still route correctly via the picker, and that the aggregator does not hallucinate a different tool (BBC, Spotify) for clearly-lights utterances. This mirrors the routing pattern established for Spotify (regex claim + aggregator tool).

#### Scenario: Skill is in the picker option set
- **WHEN** the picker prompt is constructed
- **THEN** the option set contains `control_lights` with a description naming on/off zone control

#### Scenario: Skill is in the aggregator tool set
- **WHEN** the aggregator tool list is constructed for a request that bypasses regex claims
- **THEN** the tool list contains `control_lights` with parameters `{zone: string, state: "on"|"off"}`

### Requirement: ControlLightsSkill claim takes precedence over BBC and Spotify keyword claims

The `ControlLightsSkill` SHALL be registered earlier in the skill router than `BbcSkill` and `SpotifySkill`. This ensures that utterances combining a zone name with a music-related noun do not get mis-routed (e.g. a hypothetical "play the kitchen lights playlist" is not what the user said when they said "kitchen lights on", but defensive precedence keeps the lighting skill unambiguous).

#### Scenario: Lights utterance is not stolen by Spotify keyword claim
- **WHEN** the user says "kitchen lights on" and `Spotify` is registered with its keyword claim
- **THEN** the router invokes `ControlLightsSkill::claim` before `SpotifySkill::claim` and the lights skill wins
