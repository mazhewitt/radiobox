# speech-understanding Specification

## Purpose
TBD - created by archiving change radiobox-voice-gemma4. Update Purpose after archive.
## Requirements
### Requirement: Intent recognition from utterances

The system SHALL interpret a user utterance — supplied as either a text string or a WAV audio file — and emit a single structured command drawn from a fixed set of supported BBC audio operations: `play_live_radio`, `play_podcast`, `play_programme`, `search`, `playback_control`, and `now_playing`.

#### Scenario: Text utterance requesting a live station

- **WHEN** the user runs `radiobox say "play Radio 4"`
- **THEN** the system produces a `play_live_radio` command whose resolved station is `bbc_radio_fourfm`

#### Scenario: Audio utterance requesting a podcast

- **WHEN** the user runs `radiobox listen sounds/play-desert-island-discs.wav` and the audio says "Play Desert Island Discs"
- **THEN** the system produces a `play_podcast` command whose resolved programme corresponds to Desert Island Discs

#### Scenario: Playback control utterance

- **WHEN** the user runs `radiobox say "pause"` (or supplies audio saying "pause")
- **THEN** the system produces a `playback_control` command with action `pause`

#### Scenario: Conversational wrapping is ignored

- **WHEN** the user utters "Can you put on BBC Radio 4 please"
- **THEN** the system produces a `play_live_radio` command with station resolved to `bbc_radio_fourfm`, treating "can you" / "please" as conversational padding

### Requirement: Entity resolution to canonical IDs

The system SHALL resolve human-readable entity names emitted by the model (e.g. "Radio 4", "Desert Island Discs") to the canonical IDs used by the orchestrator and existing `radiobox-common` mappings. Resolution MUST be case-insensitive and tolerate alias variants.

#### Scenario: Station alias resolves correctly

- **WHEN** the model emits station `"Radio Four"` or `"BBC Radio 4"` or `"radio 4"`
- **THEN** the resolver produces canonical ID `bbc_radio_fourfm`

#### Scenario: Podcast name matches existing mapping

- **WHEN** the model emits podcast `"In Our Time"`
- **THEN** the resolver produces the canonical programme ID registered for In Our Time in `radiobox-common`

#### Scenario: Minor transcription variants tolerated

- **WHEN** the model emits `"Desert Island Disks"` (a common mis-spelling)
- **THEN** the resolver still produces the canonical Desert Island Discs programme ID

### Requirement: Transcription traceability

Every emitted command SHALL include the model's transcription of the utterance as a `heard_text` field, so every command is debuggable without a separate transcription call.

#### Scenario: heard_text accompanies a live-radio command

- **WHEN** the user utters "Can you put on BBC Radio 4 please"
- **THEN** the resulting command exposes `heard_text` containing a transcription substantially matching "Can you put on BBC Radio 4 please"

#### Scenario: heard_text accompanies a text-mode command

- **WHEN** the user runs `radiobox say "play Radio 4"`
- **THEN** the resulting command's `heard_text` equals `"play Radio 4"` (the verbatim text input)

### Requirement: Graceful handling of unresolvable utterances

When the system cannot map an utterance to a supported tool, or can pick a tool but cannot resolve its entity against known mappings, it SHALL surface a clear, distinguishable error rather than silently succeed, invent an entity, or execute a default.

#### Scenario: No tool matches the utterance

- **WHEN** the user utters something outside the supported command surface (e.g. "What's the weather tomorrow")
- **THEN** the system exits non-zero with an error message indicating the utterance was not understood as a BBC audio command, including the `heard_text` for debugging

#### Scenario: Tool identified but entity cannot be resolved

- **WHEN** the user utters "Play Station Xyzzy" and the model correctly picks `play_live_radio` with station `"Station Xyzzy"`
- **THEN** the system exits non-zero with an error indicating the station could not be resolved, including the unresolved name and the `heard_text`

### Requirement: Warm-path latency

Warm-path text-mode intent parsing (model already loaded, tool schema prompt-cached) SHALL complete within 1500 milliseconds from CLI invocation to resolved command.

#### Scenario: Text-mode warm latency

- **WHEN** `radiobox say "play Radio 4"` is run after a prior warm call with the same tool schema
- **THEN** the command is emitted within 1500 ms

#### Scenario: Cold-start latency is reported, not silently tolerated

- **WHEN** the first call after Ollama starts incurs model-load time
- **THEN** the command still succeeds, but the system logs or reports the cold-load duration so operators can decide to warm the model at startup

### Requirement: Playback integration via existing orchestrator

Resolved commands SHALL be executed by the existing tier-routing and playback machinery in `radiobox-orchestrator` — the speech-understanding layer MUST NOT duplicate tier selection or playback invocation.

#### Scenario: Audio utterance drives BBC Sounds playback (Phase 3 gate)

- **WHEN** the user runs `radiobox listen <wav>` where the audio says "play Radio 4" and the VM service plus SOCKS proxy are available
- **THEN** the orchestrator's existing resolve → playback path runs and BBC Radio 4 audio plays in the VM, matching the Phase 2 gate's output

### Requirement: Evaluation against a test corpus

The system SHALL provide an automated evaluation that runs a user-supplied corpus of WAV recordings against the intent pipeline and reports pass/fail per file plus aggregate accuracy. The corpus manifest SHALL map each WAV file to its expected tool call (tool name and key entity argument).

#### Scenario: Eval runs the corpus and reports results

- **WHEN** the operator runs the eval against a populated corpus
- **THEN** the system reports total pass rate, per-tool pass rate, and the list of files whose emitted tool or entity did not match the manifest expectation

#### Scenario: heard_text divergence is flagged

- **WHEN** a corpus file specifies a ground-truth transcript and the model's emitted `heard_text` diverges substantially
- **THEN** the evaluation flags that file as a transcription mismatch, separately from tool/entity mismatches, so encoder quality is distinguishable from intent errors

#### Scenario: Empty or missing corpus is an explicit error

- **WHEN** the operator runs the eval but the corpus directory or manifest is absent
- **THEN** the system exits non-zero with a message pointing at the expected manifest path, rather than reporting "0 tests passed"

