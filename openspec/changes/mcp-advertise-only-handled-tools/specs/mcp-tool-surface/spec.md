## MODIFIED Requirements

### Requirement: Tool schemas are discoverable and source-of-truth identical

The orchestrator SHALL serve `GET /mcp/tools` returning the tool-schema array for exactly the tools it can run. For every tool listed, the JSON returned SHALL be byte-identical (after deterministic field ordering) to the schema shipped to the Gemma function-calling adapter in the voice bridge; the endpoint filters the shared schemas and never restates them. The listed set MAY be a proper subset of the voice bridge's tool union.

#### Scenario: GET /mcp/tools returns all seven schemas

> Heading kept verbatim because the archive CLI matches scenarios by name and
> refuses a rename; the count in it was already stale (it omitted
> `add_to_shopping_list`, which has had a handler throughout). The set is the
> eight tools below.

- **WHEN** an MCP client GETs `/mcp/tools`
- **THEN** the response is HTTP 200 with a JSON array of eight tool-definition objects
- **AND** each object has the OpenAI-compat `{ "type": "function", "function": { "name": ..., "description": ..., "parameters": ... } }` shape
- **AND** the names are exactly `play_live_radio`, `play_audio`, `list_episodes`, `search_bbc_sounds`, `playback_control`, `now_playing`, `add_to_shopping_list`, `play_spotify`
- **AND** that set is exactly the set of tools with an MCP handler (`POST /mcp/tools/<name>`, or `GET /mcp/tools/now_playing`); tools the voice bridge dispatches but the orchestrator cannot run over HTTP are not listed

#### Scenario: Schemas served match the schemas shipped to Gemma

- **WHEN** the test suite calls `GET /mcp/tools` against a running orchestrator
- **AND** independently calls the in-process voice-bridge code path that serialises tool definitions for Ollama
- **THEN** the served array compares equal (after deterministic field ordering) to that code path's array filtered to the tools with an MCP handler
- **AND** the test fails if any served schema differs from the shared module's definition of the same tool

#### Scenario: play_audio schema declares name, heard_text and an optional episode

- **WHEN** the canonical tool-schema array contains the `play_audio` entry
- **THEN** its `function.parameters` declares `name: string` (required), `heard_text: string` (required) and `episode: string` (optional)
- **AND** the `episode` description states the verbatim-token rule (stripped of "the" / "episode" / "one"), that a topic phrase ("about card shuffles") is passed through as the selector, and that it is left unset for a plain programme request

#### Scenario: list_episodes schema declares name and heard_text

- **WHEN** the canonical tool-schema array contains the `list_episodes` entry
- **THEN** its `function.parameters` declares `name: string` (required) and `heard_text: string` (required) and nothing else
- **AND** its description says it is for "what episodes are there" / "what haven't I heard" questions about a named programme, never for playing

#### Scenario: play_spotify schema declares query and heard_text

- **WHEN** the canonical tool-schema array contains the `play_spotify` entry
- **THEN** its `function.parameters` declares `query: string` (required) and `heard_text: string` (required)
- **AND** it does NOT declare a `context_uri`, `device_id`, or other Spotify-internal parameter (those are computed server-side)
