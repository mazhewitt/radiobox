## Why

Today the orchestrator's LLM intent call is driven by one global `SYSTEM_PROMPT` ([crates/radiobox-voice/src/lib.rs:36](crates/radiobox-voice/src/lib.rs#L36)) and one global `tool_definitions()` ([crates/radiobox-common/src/tool_schemas.rs:93](crates/radiobox-common/src/tool_schemas.rs#L93)) — the union of every skill's prompt rules and tool schemas. The S2 skills-router refactor extracted skill *dispatch* code but left the prompt and toolset shared. Roadmap slice S3 (per-skill prompt + schema diet) is written as if each skill already owns its prompt and tool subset, but it doesn't — the structural split is a hidden prerequisite. This change ships that split as a strictly behaviour-neutral refactor so S3 has something to slim.

## What Changes

- Each LLM-using `Skill` implementation owns its own system-prompt fragment and its own subset of the tool schema. The `Skill` trait gains `system_prompt_fragment()` and `tool_subset()` methods (defaults: `None` / empty) so skills without an LLM surface stay no-ops.
- `LlmFallthroughSkill` becomes an aggregator: at construction it takes the registered skill list, concatenates `system_prompt_fragment()` outputs in fixed registration order, unions `tool_subset()` outputs, and passes both to `ollama::chat`.
- `ollama::chat` stops hard-coding `tool_definitions()` ([crates/radiobox-voice/src/ollama.rs:91](crates/radiobox-voice/src/ollama.rs#L91)) — tools are now a call parameter.
- Global `SYSTEM_PROMPT` const and global `tool_definitions()` function are deleted. The shared header (preamble + `heard_text` contract) stays in the aggregator since it is genuinely cross-skill.
- Typed argument structs in `radiobox-common::tool_schemas` (`StartTimerArgs`, `WeatherQueryArgs`, etc.) remain in `common` — they are the wire contract for the `ollama` → skill boundary and stay shared.
- A snapshot test asserts the assembled prompt is byte-equivalent to today's `SYSTEM_PROMPT` and the assembled tool list is set-equal to today's `tool_definitions()`. That snapshot is the regression gate for this slice.

**Not in scope.** No per-skill LLM calls — every LLM-using skill still routes through the single aggregator. Prompt content stays unchanged (S3 trims it). The "pick a skill" LLM router stays deferred (separate slice, see `.scratch/routing-skill-claim-with-scoped-llm/`).

## Capabilities

### New Capabilities

None. This is a strictly internal refactor with no new user-facing capability.

### Modified Capabilities

None. Behaviour-neutral — the model sees the same prompt and the same tool list it sees today; existing `speech-understanding` requirements continue to hold without modification. The change is purely about which file the prompt and tool schema live in.

## Impact

- **Phase.** Phase 2 (voice intent). Roadmap slice S2.5 (inserted between S2 and S3).
- **Deployment targets.** Mac Studio orchestrator only. No satellite or VM changes. No content-tier impact.
- **Affected crates.**
  - `radiobox-voice`: removes global `SYSTEM_PROMPT`; `ollama::chat` signature takes `tools` parameter; `intent` plumbs assembled prompt + tools through.
  - `radiobox-common`: deletes `tool_definitions()`; keeps the typed `*Args` structs.
  - `radiobox-orchestrator`: each LLM-using skill (`BbcSkill`, `PlaybackControlSkill`, `TimerSkill`, `ShoppingListSkill`, `StopEverythingSkill`, `WeatherSkill`, `NowPlayingSkill`) gains `system_prompt_fragment()` and `tool_subset()`. `LlmFallthroughSkill` becomes the aggregator.
- **Activations buffer.** No change to JSON schema. `intent.skill` / `intent.via` continue to be populated as they are today.
- **Eval.** Existing 50-utterance corpus runs unchanged; pass/fail counts must match the pre-change baseline. The snapshot test is the primary regression gate; the eval corpus is the secondary check.
- **Risk.** Fragment ordering — Gemma is phrasing-sensitive, so registration order must mirror today's prompt section order or the assembled prompt drifts. Snapshot test catches this.
