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

### Requirement: Per-skill prompt fragments carry no cross-skill rules

Each per-skill `*_PROMPT_FRAGMENT` in `radiobox-common::skill_prompts` SHALL describe only that skill's own tool-selection rules and few-shot examples. Cross-skill disambiguation rules (e.g. "bare 'stop' is `playback_control`, NOT a timer command") SHALL live in the aggregator-owned SHARED_FOOTER, not in any per-skill fragment.

#### Scenario: Timer fragment does not name stop_everything

- **WHEN** the `TIMER_PROMPT_FRAGMENT` constant is inspected
- **THEN** it contains no reference to the `stop_everything` tool, the phrase "shut up", or the phrase "stop everything"
- **AND** the `stop_everything` examples live in the `STOP_EVERYTHING_PROMPT_FRAGMENT` instead

#### Scenario: Playback fragment does not name timer tools

- **WHEN** the `PLAYBACK_CONTROL_PROMPT_FRAGMENT` constant is inspected
- **THEN** it contains no reference to `cancel_timer`, `pause_timer`, `resume_timer`, `start_timer`, `extend_timer`, or `query_timer`

#### Scenario: Aggregator footer carries the cross-skill bare-stop / bare-pause rules

- **WHEN** the assembled system prompt is rendered
- **THEN** the SHARED_FOOTER section contains the rules "bare 'stop' → `playback_control(stop)`", "bare 'pause' → `playback_control(pause)`", "bare 'resume' → `playback_control(resume)`", and "the word 'timer' MUST appear for any *_timer tool"

## REMOVED Requirements

### Requirement: Out-of-scope utterances must elicit a refusal sentence

**Reason**: The SHARED_FOOTER instruction "For requests clearly outside the supported tools, refuse in one short sentence and do NOT call any tool." is linked to a silent prose-refusal failure mode where `gemma4:e4b` emits prose instead of a tool call even on in-scope utterances ([memory: gemma4:e4b refuses audio with "I cannot help with that"]). The wakeword satellite already suppresses empty / prose-only responses, so the user-facing behaviour for out-of-scope utterances is "nothing happens" with or without this rule. The existing `Graceful handling of unresolvable utterances` requirement continues to define the CLI/error-path behaviour for utterances that produce no tool call.

**Migration**: Remove the refuse-rule sentence from `SHARED_FOOTER` in [crates/radiobox-common/src/skill_prompts.rs](crates/radiobox-common/src/skill_prompts.rs). No downstream consumer change — activations-buffer rows with `tool: null` already represent "no tool emitted" and the eval corpus's negative-case utterances (e.g. "tell me a joke") already assert `expect=null`. Re-run the corpus after removal; if negative-case pass rate regresses, restore as a sentinel-emitting rule rather than a prose-refusal rule.
