## 1. Advertised set = handled set (orchestrator)

- [x] 1.1 Add `HANDLED_TOOLS` + `pub fn handled_tool_names()` to `crates/radiobox-orchestrator/src/http/tools.rs`, re-exported from `src/http/mod.rs`
- [x] 1.2 Gate `post_tool` on `HANDLED_TOOLS` before the dispatch match, preserving the existing `unknown MCP tool: <name>` validation error verbatim
- [x] 1.3 Filter `get_tool_schemas` (`src/http/status.rs`) to the handled names, retaining the `Value` entries so the served schemas stay byte-identical to `default_intent_tools()`, and update its doc comment

## 2. Tests

- [x] 2.1 Widen `every_bbc_tool_has_a_post_handler` into `every_advertised_tool_has_a_handler`: every advertised tool answers a handler (`now_playing` via GET); watched it go RED on `start_timer` against the un-filtered union first
- [x] 2.2 Add the inverse assertion: advertised set == `handled_tool_names()`
- [x] 2.3 Update `get_tool_schemas_returns_contract_names` to the eight names with a comment recording the decision
- [x] 2.4 Move `weather_query_schema_carries_optional_location_with_omit_rule` off the endpoint onto `default_intent_tools()`
- [x] 2.5 Compare `/mcp/tools` against the filtered union in `tests/mcp_contract_schema_health.rs::mcp_tools_schema_matches_common_source`
- [x] 2.6 Check the other `/mcp/tools` consumers (`mcp_contract_errors.rs`, `mcp_spotify_contract.rs`, `level4_*`) — no assertion depended on the union
- [x] 2.7 `cargo test -p radiobox-orchestrator` green; `make test-local` green

## 3. Spec

- [x] 3.1 Delta `speech-understanding` / "Tool schema is the single source of truth" — schema identity per advertised tool; advertised set MAY be a subset of the voice bridge's union; narrow "Adding a tool surfaces in both places automatically"
- [x] 3.2 Delta `mcp-tool-surface` / "Tool schemas are discoverable and source-of-truth identical" — the discovery scenario lists the eight handled tools
- [x] 3.3 `openspec validate mcp-advertise-only-handled-tools --strict`
- [x] 3.4 Close `.scratch/mcp-tool-handler-parity/01-non-bbc-tools-have-no-post-handler.md`
