## Context

`ranker_probe.rs` already owns a slow background loop, a cached-outcome state
and an informational `/health` block. The decision was to extend it, not copy
it.

## Decisions

**D1 — one probe, not three.** The picker (`ollama::pick_skill`), the scoped
extraction and the aggregator differ in prompt size and tool count, not in
mechanism. Every outage seen so far (0.30.9 tool calls, nvfp4 fencing,
transport) would have been caught by any one of them. One probe, one extra
call per interval.

**D2 — a new `tool_call` block, not a rename to `inference`.** The issue
suggested renaming the `/health` block if it grew past the ranker. It cannot
be renamed: `deploy/ansible/roles/verification/tasks/main.yml` waits on and
asserts `ranker.status`, `deploy/satellite/health-check.sh` reads it, the
provisioned Grafana rule keys off the `ranker liveness probe ok` / `DEGRADED`
log lines, and the shipped `content-resolution` requirement names the block.
A sibling top-level key is additive and breaks none of them.

**D3 — shopping list as the probe shape.** One tool, one unambiguous
utterance that is itself an example in the shipped prompt fragment, and no
side effects (the probe never dispatches the command — it stops at the parsed
`ToolCall`). The probe asserts the tool NAME only: argument drift is a quality
question, not a liveness one, and demanding exact arguments would make ordinary
model non-determinism read as an outage.

**D4 — `ToolCallProbeState` / `ToolCallHealth` are aliases of the ranker
types.** Identical shape and identical never-run-is-`unknown` rule; aliasing
rather than duplicating keeps the two blocks from drifting.

**D5 — same log target, distinct message text.** `target: "ranker_probe"`,
`"tool-call liveness probe ok"` (INFO; prod ships `RUST_LOG=info`) and
`"tool-call liveness probe DEGRADED"` (WARN, also visible at info). Distinct
literals so a future Grafana rule can key off them without matching the
ranker's lines.

## Risks

A model that answers the ranker but not tool calls now shows two different
block states — intended, and the reason the blocks are separate rather than
merged into one `inference` verdict.

- Reviewer finding (2026-09-21), fixed before landing: the first cut retyped
  the shopping-list prompt from `SHOPPING_LIST_PROMPT_FRAGMENT` and had already
  drifted from `SHOPPING_LIST_SCOPED_SYSTEM_PROMPT` (missing the wake-phrase
  rule). The probe now imports the skill's constant, so there is one prompt.
- Reviewer finding, fixed: the probe ran under the caller's `VoiceConfig`
  (60 s timeout) while the live scoped path uses `VoiceConfig::for_intent()`
  (15 s). The probe now takes the intent deadline, so a slow-but-correct model
  reads degraded exactly when a live turn would fail.
- Known non-signal: a `ToolCall` salvaged from prose (`salvaged: true`) reads
  healthy. It is a leading indicator of native tool-call loss; surfacing it is
  a follow-up, not a liveness verdict.

