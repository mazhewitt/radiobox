# speech-understanding Specification

## Purpose
TBD - created by archiving change radiobox-voice-gemma4. Update Purpose after archive.
## Requirements
### Requirement: Intent recognition from utterances

The system SHALL interpret a user utterance — supplied as either a text string, a WAV audio file uploaded by the CLI, or a WAV captured by the on-device wakeword service after a wake event — and emit a single structured command drawn from a fixed set of supported BBC audio operations: `play_live_radio`, `play_audio`, `search`, `playback_control`, and `now_playing`. The pipeline SHALL produce identical envelopes regardless of utterance source; the source is a diagnostic, not a behavioural switch.

#### Scenario: Text utterance requesting a live station

- **WHEN** the user runs `radiobox say "play Radio 4"`
- **THEN** the system produces a `play_live_radio` command whose resolved station is `bbc_radio_fourfm`

#### Scenario: Audio utterance requesting a curated podcast

- **WHEN** the user runs `radiobox listen sounds/play-desert-island-discs.wav` and the audio says "Play Desert Island Discs"
- **THEN** the system produces a `play_audio` command whose `name` argument matches "Desert Island Discs" (case-insensitive)
- **AND** the command resolves to the canonical Desert Island Discs programme

#### Scenario: Audio utterance requesting a non-curated brand

- **WHEN** the user utters "play the kitchen cabinet"
- **THEN** the system produces a `play_audio` command whose `name` argument is "the kitchen cabinet"
- **AND** the command does NOT default to a curated catalog brand whose name partially overlaps the utterance

#### Scenario: Wake-word-captured utterance requesting a live station

- **WHEN** the wakeword service detects a wake word and captures audio saying "play Radio 4"
- **AND** posts the captured WAV to `/listen` with `source=wakeword`
- **THEN** the system produces a `play_live_radio` command whose resolved station is `bbc_radio_fourfm`
- **AND** the command's envelope shape is identical to the CLI-uploaded WAV path

#### Scenario: Playback control utterance

- **WHEN** the user runs `radiobox say "pause"` (or supplies audio saying "pause" via either CLI or wakeword)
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

Resolved commands SHALL be executed by the existing orchestrator machinery in `radiobox-orchestrator`; the speech-understanding layer MUST NOT duplicate tier selection, resolver calls, playback invocation, or TTS invocation. The laptop CLI invokes the speech pipeline by uploading WAV audio to `/listen` or text to `/say` on the orchestrator. The orchestrator runs voice → tool-call → optional spoken response → resolver-owned playback/control/search. Playback is delegated to the resolver's `/play`, `/pause`, `/stop`, and `/state` endpoints; `RADIOBOX_PLAYBACK_TARGET` is not part of the contract.

#### Scenario: Audio utterance drives BBC Sounds playback

- **WHEN** the user runs `radiobox listen <wav>` on the laptop where the audio says "play Radio 4"
- **AND** the laptop CLI is configured with `RADIOBOX_ORCHESTRATOR_URL` pointing at a running orchestrator container
- **AND** resolver and Ollama are both reachable from the orchestrator
- **THEN** the laptop CLI uploads the WAV to `POST /listen` on the orchestrator
- **AND** the orchestrator's existing voice → tool-call → resolver playback path runs server-side
- **AND** BBC Radio 4 audio plays through the resolver-owned mpv path on the VM/Pi audio sink when audio hardware is available
- **AND** the response includes `tool: "play_live_radio"`, the resolved canonical station ID, and the resolver playback state

#### Scenario: Text utterance drives the same pipeline over /say

- **WHEN** the user runs `radiobox say "play Radio 4"` on the laptop
- **THEN** the laptop CLI POSTs `{ "text": "play Radio 4" }` to `/say` on the orchestrator
- **AND** the orchestrator runs the same voice → tool-call → resolver playback chain
- **AND** the laptop CLI prints `heard_text`, the resolved tool, and the playback result identically to the audio path

#### Scenario: Spoken confirmation is orchestrator behavior, not speech-understanding behavior

- **WHEN** `/say` resolves a text utterance to `play_live_radio`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **THEN** the orchestrator may invoke the local TTS service for a confirmation
- **AND** `radiobox-voice` remains responsible only for utterance-to-command resolution
- **AND** the speech-understanding layer does not call Piper directly

#### Scenario: Orchestrator unreachable from the laptop

- **WHEN** the laptop CLI runs `radiobox listen <wav>` or `radiobox say "..."`
- **AND** the orchestrator at `${RADIOBOX_ORCHESTRATOR_URL}` is unreachable
- **THEN** the laptop CLI exits non-zero with a clear error naming the URL it tried and a remedial hint (start the orchestrator container or override `RADIOBOX_ORCHESTRATOR_URL`)
- **AND** does not crash or stack-trace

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

### Requirement: Tool schema is the single source of truth

The same function definitions bound to Gemma SHALL be exposed verbatim by the MCP server. The schemas live in a single module that both `radiobox-voice` (model side) and `radiobox-orchestrator` (MCP HTTP side at `GET /mcp/tools`) consume. The two consumers SHALL produce byte-identical JSON (after deterministic field ordering). The unified on-demand surface SHALL expose exactly one play tool for non-live audio: `play_audio(name, heard_text)`.

#### Scenario: A test asserts schema parity between voice bridge and MCP surface

- **WHEN** the test suite serialises tool definitions via the voice-bridge code path
- **AND** independently fetches `GET /mcp/tools` from a running orchestrator
- **THEN** the two JSON arrays compare equal (after deterministic field ordering)
- **AND** the test fails if a new tool, parameter, or description is added to one consumer and not the other

#### Scenario: The voice-bridge tool list contains play_audio and not the legacy on-demand tools

- **WHEN** the voice-bridge serialises tool definitions for Ollama
- **THEN** the resulting list includes a tool named `play_audio` with parameters `{ name: string, heard_text: string }`
- **AND** the list does NOT include a tool named `play_podcast` or `play_programme`

#### Scenario: Adding a tool surfaces in both places automatically

- **WHEN** a developer adds a new tool definition to the shared schema module
- **THEN** the voice bridge ships the new tool to Gemma without further code changes
- **AND** the MCP `GET /mcp/tools` endpoint includes it on the next orchestrator restart
- **AND** the contract tests fail until a corresponding `POST /mcp/tools/<name>` handler is implemented (forcing the developer to wire the handler before merging)

### Requirement: Stop utterances resolve source-independently while playback is active

The speech-understanding pipeline SHALL resolve audio that says "stop" to `playback_control` action `stop` regardless of whether the utterance is supplied by CLI upload or by wake-word capture, and regardless of whether resolver playback is currently active.

#### Scenario: CLI stop audio resolves to playback control

- **WHEN** the operator posts `sounds/stop.wav` to orchestrator `/listen` with source `cli`
- **AND** resolver playback is currently `playing`
- **THEN** the orchestrator response reports `tool` equal to `playback_control`
- **AND** the response result includes action `stop`
- **AND** the result includes `heard_text` for diagnosis

#### Scenario: Wakeword-captured stop audio resolves to the same command

- **WHEN** the wakeword service captures a post-wake utterance saying "stop"
- **AND** posts the captured WAV to orchestrator `/listen` with source `wakeword`
- **AND** resolver playback is currently `playing`
- **THEN** the orchestrator runs the same speech-understanding path as CLI audio
- **AND** the response resolves to `playback_control` action `stop`
- **AND** the source is treated as diagnostic metadata, not as a behavioral switch

