# `GET /mcp/tools` advertises tools that `POST /mcp/tools/<name>` cannot run

Status: done (implemented 2026-09-21)
Reported: 2026-09-13
Reporter: Claude (found by the `list_episodes` implementer in
`bbc-episode-topic-and-list` task 4.4 while writing the handler-parity test)

## What is wrong

The `speech-understanding` spec says "the contract tests fail until a
corresponding `POST /mcp/tools/<name>` handler is implemented". That holds
only for the BBC tools. `GET /mcp/tools` serves the whole aggregator union
(21 tools after `list_episodes`), but `crates/radiobox-orchestrator/src/http/tools.rs`
routes only `play_live_radio`, `play_audio`, `search_bbc_sounds`,
`list_episodes`, `playback_control`, `add_to_shopping_list`, `play_spotify`.
`start_timer` (and the other timer tools), `weather`, the two maths tools,
`waste_collection_query`, `control_lights_zone_set` and `help` are advertised
but answer `unknown MCP tool: <name>`.

A first-cut parity test over the union failed on `start_timer`, so the
shipped test (`tests/http_tool_schemas.rs::every_bbc_tool_has_a_post_handler`)
is scoped to `bbc_tools()` and says so.

## Options

1. Widen the parity test to the union and add the missing handlers (each is
   a thin dispatch into the existing skill, like `list_episodes`).
2. Make `GET /mcp/tools` serve only the tools that have handlers, and amend
   the spec to say the voice bridge and MCP share the *schema module* but
   not necessarily the *advertised set*.

Option 1 matches the spec as written; option 2 is smaller. Either way the
spec's "adding a tool surfaces in both places" scenario should be re-read
against the real surface.

## Comments

- 2026-09-13 (Claude): filed from the 4.4 report; not a regression of that
  change.
- 2026-09-13 (Claude, from the 5.3 whole-change critic): the `speech-understanding` scenario "Adding a tool surfaces in both places automatically" (in the archived main spec and repeated in the topic-and-list delta) was already false for the 14 handler-less tools before this change; whichever option is taken, narrow that scenario's wording to the tools the parity test actually enforces.

- 2026-09-21 (Maz, via scratch-loop): decided option 2. Voice-bridge schemas and the MCP advertised set may differ; the MCP surface only lists what it can run.

- 2026-09-21 (Claude, implementer): **done**, option 2 implemented.
  `GET /mcp/tools` now serves `default_intent_tools()` filtered to
  `http::tools::handled_tool_names()` — `play_live_radio`, `play_audio`,
  `list_episodes`, `search_bbc_sounds`, `playback_control`, `now_playing`,
  `add_to_shopping_list`, `play_spotify` (union order, entries retained
  whole so the served schemas stay byte-identical to the shared module).
  `post_tool` rejects any name absent from `HANDLED_TOOLS` before the
  dispatch match, so the list is the gate. The parity test became
  `every_advertised_tool_has_a_handler` (both directions: every advertised
  tool answers a handler — `now_playing` on its GET route — and the
  advertised set equals `handled_tool_names()`).
  Evidence: written against the un-filtered union first, it went RED with
  "tool `start_timer` is advertised by GET /mcp/tools but has no handler:
  ... unknown MCP tool: start_timer", then GREEN once the filter landed;
  re-reverting the filter reproduces the same RED. `weather_query`'s schema
  test moved off the endpoint onto `default_intent_tools()`.
  Spec delta: `openspec/changes/mcp-advertise-only-handled-tools/`
  (`--strict` valid). No non-test consumer of the handler-less tools exists
  (grep of `deploy/`, `docs/`, `scripts/`, `design/`); `design/DESIGN.md:321`
  already described the surface as the handled subset.
