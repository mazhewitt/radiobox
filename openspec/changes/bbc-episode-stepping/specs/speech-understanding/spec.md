## MODIFIED Requirements

### Requirement: Tool schema is the single source of truth

The same function definitions bound to Gemma SHALL be exposed verbatim by the MCP server. The schemas live in a single module that both `radiobox-voice` (model side) and `radiobox-orchestrator` (MCP HTTP side at `GET /mcp/tools`) consume. The two consumers SHALL produce byte-identical JSON (after deterministic field ordering). The unified on-demand surface SHALL expose exactly one play tool for non-live audio: `play_audio(name, heard_text, episode?)`. The optional `episode` argument names WHICH episode of the programme to play and SHALL be extracted by the same rule as `play_spotify.episode`: the selector token verbatim, stripped of the filler words "the", "episode" and "one" ("play the previous More or Less" → `name = "More or Less", episode = "previous"`; "play last Saturday's More or Less" → `episode = "last saturday"`; "More or Less from yesterday" → `episode = "yesterday"`), and left unset for a plain programme request. The scoped BBC extraction and the aggregator path SHALL apply the same rule.

#### Scenario: A test asserts schema parity between voice bridge and MCP surface

- **WHEN** the test suite serialises tool definitions via the voice-bridge code path
- **AND** independently fetches `GET /mcp/tools` from a running orchestrator
- **THEN** the two JSON arrays compare equal (after deterministic field ordering)
- **AND** the test fails if a new tool, parameter, or description is added to one consumer and not the other

#### Scenario: The voice-bridge tool list contains play_audio and not the legacy on-demand tools

- **WHEN** the voice-bridge serialises tool definitions for Ollama
- **THEN** the resulting list includes a tool named `play_audio` with parameters `{ name: string, heard_text: string, episode?: string }`
- **AND** the list does NOT include a tool named `play_podcast` or `play_programme`

#### Scenario: The episode selector is extracted verbatim and stripped of filler

- **WHEN** the user says "play the previous More or Less" (or "play the one before More or Less", "play last Saturday's More or Less", "play More or Less from yesterday")
- **THEN** the system produces a `play_audio` command whose `name` matches "More or Less" (case-insensitive) and whose `episode` is `previous` (respectively `before`, `last saturday`, `yesterday`)
- **AND** "play More or Less" alone produces `play_audio` with `episode` unset

#### Scenario: Adding a tool surfaces in both places automatically

- **WHEN** a developer adds a new tool definition to the shared schema module
- **THEN** the voice bridge ships the new tool to Gemma without further code changes
- **AND** the MCP `GET /mcp/tools` endpoint includes it on the next orchestrator restart
- **AND** the contract tests fail until a corresponding `POST /mcp/tools/<name>` handler is implemented (forcing the developer to wire the handler before merging)
