## ADDED Requirements

### Requirement: PlaybackControlSkill volume claim tolerates natural-language phrasings

In addition to the base volume patterns (`louder` / `turn it up` / `turn that up` / `volume up` → `VolumeUp`; `quieter` / `turn it down` / `turn that down` / `volume down` → `VolumeDown`), `PlaybackControlSkill` SHALL claim the common natural-language volume phrasings that users actually say, so a degraded turn reaches the regex fast-path instead of falling through to the LLM aggregator.

The extended forms SHALL include at least: `quiet` / `quieten`, `turn it down a bit` / `turn it up a bit`, `down a bit` / `up a bit`, `a bit louder` / `a bit quieter`, `lower` / `lower the volume`, `raise` / `raise the volume`. Every extended pattern SHALL remain **fully anchored to the whole normalised utterance** (`^...$`), preserving the invariant that the early playback claim slot cannot steal partial-match utterances from `BbcSkill`, `SpotifySkill`, or other skills. A claim under these patterns SHALL bypass the picker and the LLM aggregator, identical to the base patterns.

#### Scenario: "turn it down a bit" claims VolumeDown

- **WHEN** the orchestrator receives the utterance `"turn it down a bit"`
- **THEN** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with `PlaybackAction::VolumeDown`
- **AND** the picker and the LLM aggregator are not invoked

#### Scenario: "a bit louder" claims VolumeUp

- **WHEN** the orchestrator receives the utterance `"a bit louder"`
- **THEN** the resolved action is `PlaybackAction::VolumeUp`

#### Scenario: "quieten" claims VolumeDown

- **WHEN** the orchestrator receives the utterance `"quieten"` (or `"quiet"`)
- **THEN** the resolved action is `PlaybackAction::VolumeDown`

#### Scenario: Extended volume patterns do not steal non-volume utterances

- **WHEN** the orchestrator receives `"play radio 4"`, `"set a five minute timer"`, or `"stop everything"`
- **THEN** `PlaybackControlSkill::try_dispatch` returns `None` for the volume patterns
- **AND** routing proceeds to the appropriate skill / picker / aggregator unchanged

### Requirement: Unrecoverable ASR mis-transcriptions fall through, not crash

When a stripped utterance matches no playback regex and is not a recoverable near-miss of a known volume verb, it SHALL fall through to the aggregator as today. The orchestrator MUST NOT attempt to force an arbitrary mis-transcription (e.g. `"quanta"`) into a volume command via an unsafe heuristic. Any optional fuzzy near-miss snap SHALL apply only when the entire normalised utterance is a single token within a tightly bounded edit distance of a known volume verb.

#### Scenario: Unrecoverable token falls through cleanly

- **WHEN** the orchestrator receives a single-token utterance that is not within the bounded edit distance of any volume verb (e.g. `"quanta"`)
- **THEN** `PlaybackControlSkill` does NOT claim it as a volume command
- **AND** the utterance falls through to the aggregator without error in the claim path

#### Scenario: Bounded near-miss snap is conservative

- **WHEN** a fuzzy near-miss snap is enabled and the normalised utterance is a single token within the bounded edit distance of a volume verb
- **THEN** it MAY claim the corresponding `VolumeUp` / `VolumeDown` action
- **AND** a multi-token utterance is never snapped by this rule
