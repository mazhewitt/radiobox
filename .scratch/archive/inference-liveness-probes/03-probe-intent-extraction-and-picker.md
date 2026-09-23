# Same liveness treatment for scoped intent extraction and the picker

Status: done (implemented 2026-09-21; Grafana rule for the tool_call block is a follow-up, note it)
Reported: 2026-07-28
Reporter: claude (ranker-liveness-probe design)

## What

The ranker is one of three LLM calls on the turn path. The scoped
intent-extraction call (per-skill prompt + 1–3 tools) and the picker LLM
fallback can degrade silently in exactly the ways the ranker did: process
alive, model answering, output wrong (see the nvfp4 `think:false`
hallucination and JSON-fencing memories). Process liveness says nothing about
either.

## Decision needed

- One probe that exercises `ollama::chat` with a tool-call shape and checks
  the tool name comes back (cheap, catches transport + tool-calling
  regressions like Ollama 0.30.9), **or**
- one probe per call shape (ranker / scoped extraction / picker), each with
  its own `/health` block.

The first is enough to catch every outage seen so far; the second is what
the spec language ("distinguish answered-wrong from unreachable") implies for
each surface. Recommend the first, extending `ranker_probe.rs` rather than
copying it, and renaming the health block to `inference` if it grows past the
ranker.

Test surface: `crates/radiobox-orchestrator/src/ranker_probe.rs` tests
(stub Ollama), same pattern as tasks 1.1–1.3 of the archived change.


## Comments

- 2026-09-21 (Maz, via scratch-loop): decided the first option — one shared probe extending `ranker_probe.rs`. Per-call-shape probes rejected as three times the traffic for no outage class seen so far.

- 2026-09-21 (scratch-loop, opus-implementer): **done.** One shared probe, as
  decided. `ranker_probe::probe_tool_call_once` calls the REAL
  `radiobox_voice::ollama::chat(.., think=false)` — the same function
  `skills::scoped_extract::scoped_intent_chat` uses — with the utterance
  "add spaghetti to the shopping list" against the shipped one-entry
  `shopping_list_tools()` and a prompt built from the real
  `SHOPPING_LIST_PROMPT_FRAGMENT`. Healthy iff a `ToolCall` named
  `add_to_shopping_list` comes back (name only; argument drift is a quality
  question, not a liveness one). Degraded reasons distinguish transport
  (`OllamaUnreachable`), "answered wrong: no tool call in the reply"
  (`NoToolCall` — the Ollama 0.30.9 class) and "answered wrong: expected
  tool … got …". Logs `info!` "tool-call liveness probe ok" /
  `warn!` "tool-call liveness probe DEGRADED" on `target: "ranker_probe"`
  (both visible at `RUST_LOG=info`).
  **Deviation from the decision line, deliberate:** the `/health` block was
  NOT renamed to `inference`. `ranker` is consumed by the verification role,
  `health-check.sh`, the provisioned `ranker-probe-degraded.yml` rule and the
  shipped `content-resolution` requirement; a rename breaks all four. Added a
  SIBLING top-level `tool_call` block with the same shape instead
  (`ToolCallProbeState`/`ToolCallHealth` are aliases of the ranker types so the
  two cannot drift). The `ranker` block, its log lines and its behaviour are
  unchanged.
  One background loop still: `run_ranker_probe` gained a
  `tool_call_state` parameter and runs ranker → tool-call sequentially per
  tick; no new env vars (`orchestrator.env.j2` comment updated to say the one
  schedule drives both).
  Tests: 6 new in `ranker_probe.rs` + 1 in `tests/http_tool_schemas.rs`
  (`tool_call` shape AND the unchanged `ranker` block). RED first (missing API
  → 12 compile errors). Mutation-checked: dropping the tool-name equality and
  the `NoToolCall` reason → the wrong-tool and prose tests go red; removing the
  tool-call probe from the loop → the shared-loop test goes red; renaming the
  serialised field → the /health test goes red. All restored byte-identically.
  `cargo test -p radiobox-orchestrator` EXIT=0 (51 test blocks, 0 failed);
  `openspec validate tool-call-liveness-probe --strict` ok.
  **Follow-up owed:** no Grafana alert rule keys off the new block/lines yet —
  add one next to `ranker-probe-degraded.yml` (issue 01 is the template), and
  neither `health-check.sh` nor the verification role reads `tool_call` (issue
  02 is the template). Separate picker/aggregator probes remain out of scope.
- 2026-09-21 (scratch-loop, post-critic): two fixes before landing — the probe now sends `SHOPPING_LIST_SCOPED_SYSTEM_PROMPT` itself (the first cut had retyped it and already lacked the wake-phrase rule) and runs under `VoiceConfig::for_intent()`'s 15 s deadline rather than the caller's 60 s, so a slow-but-correct model reads degraded when a live turn would fail. Both pinned by tests. `make test-local` EXIT=0 after the fixes.

