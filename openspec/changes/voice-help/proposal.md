# Voice help — retrieval-only `help(topic, subtopic)` skill

## Why

Today a help question ("what can you do?", "how do timers work?") falls into the no-route path and gets "Sorry, I didn't get that" (`listen/mod.rs`). The 01 spike (`.scratch/voice-help/RESULTS.md`, signed off 2026-07-26) proved prod Gemma (nvfp4, think:false) can be trusted to *classify* help questions — zero turn-stealing across 14 negative controls, 95% tool+topic accuracy — so the zero-trust retrieval core can land now.

## What Changes

- New `help` skill registered in the skill registry, contributing a `system_prompt_fragment()` and a `help(topic?, subtopic?)` tool to the aggregator union (`LlmAggregate::from_registry`). Topics are a closed enum in the tool schema.
- Skills gain an optional `help_fragment()` on the same registration seam as prompt fragments: topic, subtopics, human-authored spoken text, and example phrasings. Help content lives beside the capability it describes and can never drift from the tool surface.
- Answer path is retrieval-only: the handler looks up authored text and speaks it via the existing confirmation seam (`dispatch_confirmation`). No resolver call, no second LLM call, nothing model-generated is ever spoken.
- Bare "what can you do?" (no topic) → short category-level overview (~15 s max), ending with an invitation to ask a topic question. Never enumerates the 19 tools.
- Unknown/unmatched subtopic → nearest-subtopic fallback (topic-level "basics" answer).
- Closed-loop authored-doc test: every taught phrasing must re-parse through the real intent extractor to the expected tool (the spike caught a doc teaching a phrase that silently fired `extend_timer`).

Constraint carried from the spike: the timers `multiple` subtopic may only teach "set a NEW timer…" until `.scratch/timer-improvements/05` lands.

## Capabilities

### New Capabilities
- `voice-help`: spoken help/teaching surface — topic/subtopic help answers, capability overview, phrasing guarantees (taught phrases must parse), turn-stealing protections.

### Modified Capabilities
- `skill-routing`: the aggregator union gains the help tool and skills gain an optional help-fragment contribution; the requirement that question-shaped *commands* still route to their action (no turn-stealing) becomes explicit.

## Impact

- **Phase**: Phase 2 (current). **Tiers**: none — no content resolution; orchestrator-only. **Targets**: Mac Studio orchestrator (prod), dev VM for `make test-all`.
- Code: `crates/radiobox-orchestrator/src/skills/` (new `help.rs`, registry/trait seam, `llm_fallthrough.rs` union), `confirmation.rs` dispatch reuse, per-skill authored help docs.
- Gates: G1 passed (spike). G2 before done: corpus replay with the help fragment added shows no regression on existing intents, per-quant against prod nvfp4. `make test-all` green.
- Out of scope: grounded compose fallback (issue 03, flagged), no-route teaching backstop (issue 04), follow-up window after help answers.
