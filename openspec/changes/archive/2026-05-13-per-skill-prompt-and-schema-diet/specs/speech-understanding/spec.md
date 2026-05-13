## ADDED Requirements

### Requirement: Playback control action vocabulary covers the full runtime enum

The `playback_control` tool schema's `action` enum SHALL include all seven wire values the runtime `PlaybackAction` enum accepts (snake_case names from its `#[serde(rename_all = "snake_case")]`): `pause`, `resume`, `stop`, `volume_up`, `volume_down`, `next`, `previous`. The intent parser SHALL emit any of these seven values when the corresponding utterance is recognised. The prompt fragment for `PlaybackControlSkill` SHALL list human trigger phrases for each value (e.g. "turn it up" / "louder" → `volume_up`; "turn it down" / "quieter" → `volume_down`; "skip" / "next" → `next`; "go back" / "previous" → `previous`).

#### Scenario: Louder utterance produces playback_control(action="volume_up")

- **WHEN** the user utters "louder" or "turn it up"
- **THEN** the parser emits `playback_control` with `action: "volume_up"`
- **AND** the orchestrator's dispatch path routes to the runtime `PlaybackAction::VolumeUp` handler

#### Scenario: Next utterance produces playback_control(action="next")

- **WHEN** the user utters "next" or "skip"
- **THEN** the parser emits `playback_control` with `action: "next"`
- **AND** the orchestrator's dispatch path routes to the runtime next-track handler

#### Scenario: Previous utterance produces playback_control(action="previous")

- **WHEN** the user utters "previous" or "go back"
- **THEN** the parser emits `playback_control` with `action: "previous"`

#### Scenario: Quieter utterance produces playback_control(action="volume_down")

- **WHEN** the user utters "quieter" or "turn it down"
- **THEN** the parser emits `playback_control` with `action: "volume_down"`

#### Scenario: Schema enum matches the runtime enum

- **WHEN** the `playback_control` tool schema is inspected
- **THEN** the `action` field's `enum` list equals `["pause","resume","stop","volume_up","volume_down","next","previous"]` in some order
- **AND** every value in that enum deserialises to a `PlaybackAction` runtime variant via the existing snake_case `serde` rename

### Requirement: Aggregator footer carries the cross-skill disambiguation rules

The aggregator's `SHARED_FOOTER` SHALL carry the cross-skill bare-verb disambiguation rules (`bare stop → playback_control(stop)`, `bare pause → playback_control(pause)`, `bare resume → playback_control(resume)`, `timer keyword required for *_timer tools`), the `heard_text` contract, and the wake-phrase rule. The footer SHALL NOT carry a refuse-on-out-of-scope rule; slice S3 removed it as a prompt-side change (it was linked to a silent prose-refusal failure mode and the wakeword satellite already suppresses empty / prose-only responses).

#### Scenario: Aggregator footer carries the cross-skill bare-stop / bare-pause rules

- **WHEN** the assembled system prompt is rendered
- **THEN** the SHARED_FOOTER section contains the rules "bare 'stop' → `playback_control(stop)`", "bare 'pause' → `playback_control(pause)`", "bare 'resume' → `playback_control(resume)`", and "the word 'timer' MUST appear for any *_timer tool"

#### Scenario: Aggregator footer does not carry an out-of-scope refusal rule

- **WHEN** the assembled `SHARED_FOOTER` is inspected
- **THEN** it contains no instruction asking the model to "refuse" requests "clearly outside the supported tools"
- **AND** out-of-scope utterances surface as `tool: null` activations rows rather than prose refusals
