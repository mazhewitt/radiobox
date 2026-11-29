## Why

Ticket `20-kev-verdict-over-the-spotify-shortlist` needs real Spotify shortlists to replay through Kev. The `spotify search shortlist` log line (ticket 19, unit 1) records them for new turns, but the 37 November queries can only be re-run through a search that plays nothing. The orchestrator is the only holder of the Spotify token, so this cannot be a script (`.scratch/search-improvements/19-log-the-spotify-shortlist.md`, unit 2).

## What Changes

- New MCP tool `POST /mcp/tools/search_spotify`: the `play_spotify` arguments, the same search rungs, and every rung's shortlist returned, with `picked` on the candidate `play_spotify` would choose. It never calls `/v1/me/player/*`, never touches the device or the provider state.
- Its schema lives in the shared schema module as an MCP-only tool (`mcp_only_tools`): served by `GET /mcp/tools`, never shipped to Gemma, so the voice model cannot pick it.
- `GET /mcp/tools` now lists eight tools.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `mcp-tool-surface`: the schema-parity requirement admits shared MCP-only tools; the HTTP surface gains `search_spotify`.
- `speech-understanding`: "Tool schema is the single source of truth" admits the shared MCP-only list (served by `GET /mcp/tools`, never bound to Gemma), with the same wording as `mcp-tool-surface`.

## Impact

Orchestrator only (`http/tools.rs`, `http/status.rs`, `spotify/search_shortlist.rs`) plus `radiobox-common/src/skill_prompts.rs`. No resolver contract change. No voice behaviour change. The Pi replay of the November queries is a human step after deploy.
