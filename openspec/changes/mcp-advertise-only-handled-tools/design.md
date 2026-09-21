## Context

Two consumers read the shared schema module `skill_prompts`: the voice bridge
(binds the union to Gemma) and the MCP HTTP surface (`GET /mcp/tools`). Only
the second one has to *execute* what it lists.

## Decision

The advertised set is a filter over the union, keyed by an explicit
`HANDLED_TOOLS` list in `http::tools`.

- **Filter, never copy.** `get_tool_schemas` retains whole `Value` entries from
  `default_intent_tools()`. Byte-identity with the shared module is therefore
  structural, not asserted-by-hand, and the union's order is preserved.
- **One list, two readers.** `handled_tool_names()` is read by
  `get_tool_schemas` (to filter) and by the parity test (both directions).
- **The list is the gate, not the match.** `post_tool` returns
  `unknown MCP tool: <name>` for anything absent from `HANDLED_TOOLS` *before*
  the dispatch match, so a name can never be handled without being in the list,
  which means it can never be handled without being advertised. The converse —
  a list entry with no match arm — falls through to the same error and is caught
  by the forward direction of the parity test. The error message and status for
  an unknown tool are unchanged.

## Alternatives considered

- **Option 1 (from the issue): add the thirteen missing handlers.** Matches the
  old spec wording, but ships an untested HTTP surface for skills whose only
  real caller is the voice bridge.
- **Derive the handled set from the match arms** (macro over the dispatch).
  Rejected: a declarative macro over `post_tool`'s heterogeneous arms buys a
  compile-time tie at the cost of making the busiest handler in the crate
  unreadable. The pre-match gate plus the two-directional parity test is the
  cheaper equivalent.

## Risks

- An MCP client that discovered a tool it could not call loses the listing. Grep
  of `deploy/`, `docs/`, `scripts/` and `design/` found no consumer of the
  handler-less names; `design/DESIGN.md:321` already documents the surface as
  the handled subset.

- "Handled" means "has a code path", not "works end to end": `search_bbc_sounds`
  stays advertised although `.scratch/bbc-search-endpoint-missing/01` records it
  calling a resolver route that does not exist. That is a separate, undecided
  issue; an MCP client listing tools should not read this surface as a
  functional guarantee.
- `HANDLED_TOOLS` is one more hand-maintained list that must track the
  `post_tool` match arms — a small instance of the registration-surface
  duplication tracked in `.scratch/architecture-debt-survey/04`, which should
  fold it in when it consolidates per-skill registration.

