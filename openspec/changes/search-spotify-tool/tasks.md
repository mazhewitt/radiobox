## 1. search_spotify

- [x] 1.1 RED: `crates/radiobox-orchestrator/tests/mcp_tool_surface_search_spotify.rs` (listed, both rungs' shortlists, no `/v1/me/player/*`, provider unchanged, validation, unauthorised, not in the voice union).
- [x] 1.2 GREEN: `mcp_only_tools` / `search_spotify_schema` in `skill_prompts.rs`; `GET /mcp/tools` serves them after the union; `search_spotify` arm in `post_tool`; `SpotifyClient::search_shortlists`.
- [x] 1.3 Update the seven-tool tests and the parity tests for the MCP-only list.
- [ ] 1.4 On archive: diff `openspec/specs/` (mcp-tool-surface and speech-understanding), re-read the tests linked to the modified scenarios (incl. `mcp_contract_schema_health.rs::mcp_tools_schema_matches_common_source`, `speech_understanding_shared_tool_mcp_gated_by_handled_list.rs::mcp_tools_advertises_a_shared_tool_only_when_it_is_handled`) and `spec_trace.py promote` them.
- [ ] 1.5 **[human]** After deploy, replay the 37 November queries on the Pi into `.scratch/search-improvements/probe-2026-11-29/`.
