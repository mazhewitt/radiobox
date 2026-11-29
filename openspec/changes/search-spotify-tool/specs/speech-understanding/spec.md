## MODIFIED Requirements

### Requirement: Tool schema is the single source of truth

The same function definitions bound to Gemma SHALL be exposed verbatim by the MCP server. The schemas live in a single module that both `radiobox-voice` (model side) and `radiobox-orchestrator` (MCP HTTP side at `GET /mcp/tools`) consume. For every tool it advertises, the MCP server SHALL serve JSON byte-identical (after deterministic field ordering) to the shared module's definition of that tool — it filters the shared schemas, it never restates them. `GET /mcp/tools` SHALL advertise exactly the tools that have an MCP handler, which MAY be a proper subset of the tool union the voice bridge binds to Gemma; a tool the orchestrator cannot run SHALL NOT be advertised. The shared module MAY also define MCP-only diagnostic tools (`search_spotify`), kept in a separate list that the voice bridge never binds to Gemma; `GET /mcp/tools` serves the handled tools of the union followed by the handled MCP-only tools, each byte-identical to the shared module's definition, and no tool is in both lists. The unified on-demand surface SHALL expose exactly one play tool for non-live audio: `play_audio(name, heard_text, episode?)`, and one listing tool: `list_episodes(name, heard_text)` for "what episodes of X are there" / "what X episodes haven't I heard" questions, which never plays. The optional `episode` argument names WHICH episode of the programme to play and SHALL be extracted by the same rule as `play_spotify.episode`: the selector token verbatim, stripped of the filler words "the", "episode" and "one" ("play the previous More or Less" → `name = "More or Less", episode = "previous"`; "play last Saturday's More or Less" → `episode = "last saturday"`; "More or Less from yesterday" → `episode = "yesterday"`), and left unset for a plain programme request. A topic phrase ("play the More or Less about card shuffles" → `name = "More or Less", episode = "about card shuffles"`; "the one with the seagulls" → `episode = "with the seagulls"`) SHALL be passed through as the selector verbatim, with the programme name left out of it. The scoped BBC extraction and the aggregator path SHALL apply the same rule.

#### Scenario: A test asserts schema parity between voice bridge and MCP surface

- **WHEN** the test suite serialises tool definitions via the voice-bridge code path
- **AND** independently fetches `GET /mcp/tools` from a running orchestrator
- **THEN** the fetched array compares equal (after deterministic field ordering) to the voice-bridge array followed by the shared module's MCP-only tools, filtered to the tools with an MCP handler
- **AND** no MCP-only tool appears in the voice-bridge array
- **AND** the test fails if a parameter or description is added to one consumer and not the other, or if a tool the MCP surface advertises differs in any byte from the shared module's definition

#### Scenario: The voice-bridge tool list contains play_audio and not the legacy on-demand tools

- **WHEN** the voice-bridge serialises tool definitions for Ollama
- **THEN** the resulting list includes a tool named `play_audio` with parameters `{ name: string, heard_text: string, episode?: string }`
- **AND** the list does NOT include a tool named `play_podcast` or `play_programme`

#### Scenario: The episode selector is extracted verbatim and stripped of filler

- **WHEN** the user says "play the previous More or Less" (or "play the one before More or Less", "play last Saturday's More or Less", "play More or Less from yesterday")
- **THEN** the system produces a `play_audio` command whose `name` matches "More or Less" (case-insensitive) and whose `episode` is `previous` (respectively `before`, `last saturday`, `yesterday`)
- **AND** "play More or Less" alone produces `play_audio` with `episode` unset

#### Scenario: A topic phrase is passed through as the selector

- **WHEN** the user says "play the More or Less about card shuffles" (or "play the More or Less episode with the seagulls")
- **THEN** the system produces `play_audio` with `name` matching "More or Less" and `episode` of `about card shuffles` (respectively `with the seagulls`)
- **AND** the programme name does not appear in `episode`

#### Scenario: A listing question produces list_episodes, not play_audio

- **WHEN** the user says "what other More or Less episodes are there?" (or "what More or Less episodes haven't I heard?")
- **THEN** the system produces `list_episodes` with `name` matching "More or Less"
- **AND** it does NOT produce `play_audio`

#### Scenario: Adding a tool surfaces in both places automatically

- **WHEN** a developer adds a new tool definition to the shared schema module's tool union
- **THEN** the voice bridge ships the new tool to Gemma without further code changes
- **AND** the MCP `GET /mcp/tools` endpoint includes it only once a corresponding `POST /mcp/tools/<name>` handler is wired and the tool is added to the orchestrator's handled-tool list
- **AND** a tool added to the shared module's MCP-only list is never shipped to Gemma, and is served by `GET /mcp/tools` only once it is handled
- **AND** the parity test fails if a handled tool is missing from the advertised list, if an advertised tool has no handler, or if a handled tool is in both the union and the MCP-only list or in neither

