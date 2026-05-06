## MODIFIED Requirements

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
