# `GET /mcp/tools` advertises tools that `POST /mcp/tools/<name>` cannot run

Status: ready-for-human (triaged 2026-09-13) — option 1 (widen the parity test, add ~14 thin handlers) vs option 2 (advertise only what has a handler, narrow the spec scenario). Either is loop-able once picked; option 2 is the smaller diff and matches how the surface is actually used.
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
