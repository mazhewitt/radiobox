## MODIFIED Requirements

### Requirement: Playback integration via existing orchestrator

Resolved commands SHALL be executed by the existing tier-routing and playback machinery in `radiobox-orchestrator` — the speech-understanding layer MUST NOT duplicate tier selection or playback invocation. From slice 5 onwards the orchestrator runs as a containerised HTTP service on the VM; the laptop CLI invokes the speech pipeline by uploading the WAV (or text) to the orchestrator's `/listen` (or `/say`) endpoint, and the orchestrator runs voice → tool-call → resolve → playback server-side against its configured `RADIOBOX_PLAYBACK_TARGET` (`dry_run` by default, `vm` for audible playback).

#### Scenario: Audio utterance drives BBC Sounds playback (Phase 3 gate)

- **WHEN** the user runs `radiobox listen <wav>` on the laptop where the audio says "play Radio 4"
- **AND** the laptop CLI is configured with `RADIOBOX_ORCHESTRATOR_URL` pointing at a running orchestrator container
- **AND** vm-service and Ollama are both reachable from the orchestrator
- **THEN** the laptop CLI uploads the WAV to `POST /listen` on the orchestrator
- **AND** the orchestrator's existing resolve → playback path runs server-side
- **AND** when the orchestrator's playback target is `vm`, BBC Radio 4 audio plays on the VM's ALSA sink, matching the Phase 2 gate's audible-output intent
- **AND** when the orchestrator's playback target is `dry_run`, the orchestrator returns success after a HEAD-check without producing audio
- **AND** in either case the response includes `tool: "play_live_radio"`, the resolved canonical station ID, and the playback target used

#### Scenario: Text utterance drives the same pipeline over /say

- **WHEN** the user runs `radiobox say "play Radio 4"` on the laptop
- **THEN** the laptop CLI POSTs `{ "text": "play Radio 4" }` to `/say` on the orchestrator
- **AND** the orchestrator runs the same voice → tool-call → resolve → playback chain
- **AND** the laptop CLI prints `heard_text`, the resolved tool, and the playback result identically to the audio path

#### Scenario: Orchestrator unreachable from the laptop

- **WHEN** the laptop CLI runs `radiobox listen <wav>` or `radiobox say "..."`
- **AND** the orchestrator at `${RADIOBOX_ORCHESTRATOR_URL}` is unreachable
- **THEN** the laptop CLI exits non-zero with a clear error naming the URL it tried and a remedial hint (start the orchestrator container or override `RADIOBOX_ORCHESTRATOR_URL`)
- **AND** does not crash or stack-trace

### Requirement: Tool schema is the single source of truth

The same function definitions bound to Gemma SHALL be exposed verbatim by the MCP server. From slice 5 onwards the schemas live in a single module that both `radiobox-voice` (model side) and `radiobox-orchestrator` (MCP HTTP side at `GET /mcp/tools`) consume. The two consumers SHALL produce byte-identical JSON (after deterministic field ordering).

#### Scenario: A test asserts schema parity between voice bridge and MCP surface

- **WHEN** the test suite serialises tool definitions via the voice-bridge code path
- **AND** independently fetches `GET /mcp/tools` from a running orchestrator
- **THEN** the two JSON arrays compare equal (after deterministic field ordering)
- **AND** the test fails if a new tool, parameter, or description is added to one consumer and not the other

#### Scenario: Adding a tool surfaces in both places automatically

- **WHEN** a developer adds a new tool definition to the shared schema module
- **THEN** the voice bridge ships the new tool to Gemma without further code changes
- **AND** the MCP `GET /mcp/tools` endpoint includes it on the next orchestrator restart
- **AND** the contract tests fail until a corresponding `POST /mcp/tools/<name>` handler is implemented (forcing the developer to wire the handler before merging)
