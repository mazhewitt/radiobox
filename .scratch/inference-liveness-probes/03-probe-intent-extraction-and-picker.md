# Same liveness treatment for scoped intent extraction and the picker

Status: ready-for-agent (decided 2026-09-21, Maz: **one shared probe** — extend `ranker_probe.rs` with a single tool-call-shaped `ollama::chat` probe that asserts the tool name comes back; do not copy the probe per call shape; rename the `/health` block to `inference` if it grows past the ranker)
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
