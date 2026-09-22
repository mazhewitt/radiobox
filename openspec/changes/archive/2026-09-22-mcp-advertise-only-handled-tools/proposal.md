## Why

`GET /mcp/tools` served the whole aggregator tool union (21 tools from
`radiobox_common::skill_prompts::default_intent_tools`), but
`crates/radiobox-orchestrator/src/http/tools.rs` routes only eight of them.
The other thirteen — the timer family, `weather_query`, `calculate`,
`convert`, `waste_collection_query`, `control_lights_zone_set`, `help` — were
advertised to MCP clients and answered `unknown MCP tool: <name>` when called.
The `speech-understanding` scenario "Adding a tool surfaces in both places
automatically" claimed the contract tests fail until a handler exists; that was
only ever true for the BBC subset, which is why the shipped parity test is
scoped to `bbc_tools()`.

Filed as `.scratch/mcp-tool-handler-parity/01-non-bbc-tools-have-no-post-handler.md`;
decided 2026-09-21 (Maz): **option 2** — the MCP surface lists only what it can
run. Those thirteen tools are dispatched by the voice bridge, not by MCP;
adding thirteen thin HTTP handlers for a surface nothing calls is cost without
a caller.

## What Changes

- **Change** `GET /mcp/tools` to serve `default_intent_tools()` **filtered** to
  the tools with an MCP handler: `play_live_radio`, `play_audio`,
  `list_episodes`, `search_bbc_sounds`, `playback_control`, `now_playing`,
  `add_to_shopping_list`, `play_spotify` — in the union's order. It filters;
  it never re-serialises or copies a definition, so each served schema stays
  byte-identical to the shared module's.
- **Add** `http::tools::handled_tool_names()` (backed by a `HANDLED_TOOLS`
  const) as the single source of truth for that set. `post_tool` rejects any
  name absent from it before the dispatch match, so the list is the gate.
- **Change** the parity test `every_bbc_tool_has_a_post_handler` into
  `every_advertised_tool_has_a_handler`: every advertised tool answers its
  handler (`now_playing` on its GET route), and the advertised set equals
  `handled_tool_names()` so a new handler cannot be left unadvertised.
- **Change** the schema-identity contract test to compare `/mcp/tools` with the
  filtered union, keeping the byte-identity proof.
- **Change** the `weather_query` schema test to read the shared module rather
  than the endpoint — it is about the schema, not the MCP surface.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `speech-understanding`: the shared schema module stays the single source of
  truth, but the voice bridge's tool union and the MCP advertised set are no
  longer required to be the same set; the MCP server must serve a byte-identical
  schema for every tool it advertises, and advertise exactly the tools it can run.
- `mcp-tool-surface`: the discovery scenario's name list becomes the eight
  handled tools (it already understated the truth — it omitted
  `add_to_shopping_list`, which has a handler) and is defined as exactly the
  handled set.

## Impact

- **Code**: `crates/radiobox-orchestrator/src/http/status.rs`,
  `src/http/tools.rs`, `src/http/mod.rs`,
  `tests/http_tool_schemas.rs`, `tests/mcp_contract_schema_health.rs`.
- **Runtime**: MCP clients see 8 tools instead of 21. The 13 dropped tools were
  unreachable over MCP anyway (HTTP 400 `unknown MCP tool`), so no working call
  is lost. The voice/aggregator path is untouched — it consumes
  `default_intent_tools()` directly, not the endpoint.
- **Out of scope**: writing MCP handlers for the timer/weather/maths/waste/
  lights/help tools (option 1), and any change to the schemas themselves.
- **Phase / targets**: orchestrator only; no resolver, satellite or deploy change.
