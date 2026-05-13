## Context

The S2 skills-router refactor (`crates/radiobox-orchestrator/src/skills/`) extracted dispatch into per-skill files but left the LLM call shape unchanged. Today:

- `radiobox-voice` exposes one `intent(input, cfg)` entry point ([crates/radiobox-voice/src/lib.rs:137](crates/radiobox-voice/src/lib.rs#L137)) backed by a const `SYSTEM_PROMPT` ([lib.rs:36](crates/radiobox-voice/src/lib.rs#L36)).
- `ollama::chat` hard-codes `tools: tool_definitions()` in the Ollama request body ([crates/radiobox-voice/src/ollama.rs:91](crates/radiobox-voice/src/ollama.rs#L91)).
- `tool_definitions()` lives in `radiobox-common` ([tool_schemas.rs:93](crates/radiobox-common/src/tool_schemas.rs#L93)) and returns the union of all skills' schemas.
- `LlmFallthroughSkill` calls `intent`, gets back a `ResolvedCommand`, then `dispatch_resolved` ([crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs:86](crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs#L86)) demuxes by `ResolvedPlayable` variant back to each skill.

Roadmap slice S3 ("per-skill prompt and schema diet") is written as if each skill already owns its prompt + tool subset, but that ownership doesn't exist yet. This change is the structural prerequisite — strictly behaviour-neutral so any S3 accuracy delta is attributable to prompt content, not to plumbing.

The design discipline mirrors S2's: refactor with snapshot equivalence as the gate, no expected accuracy movement, eval corpus as a secondary check.

## Goals / Non-Goals

**Goals.**
- Move the source of truth for each LLM-using skill's prompt fragment and tool schema into that skill's file.
- Replace the global `SYSTEM_PROMPT` const and global `tool_definitions()` function with assembly from per-skill registrations.
- Keep the assembled prompt byte-equivalent to today's `SYSTEM_PROMPT` and the assembled tool list set-equal to today's `tool_definitions()`. Enforce via a snapshot test.
- Leave wire behaviour (Ollama request body, response parsing, dispatch outcomes) bit-for-bit identical.

**Non-Goals.**
- Trimming prompt content (that is S3).
- Per-skill LLM calls. Every LLM-using skill continues to route through the single `LlmFallthroughSkill` aggregator with one Gemma call per turn.
- Replacing the global tool-call with a "pick a skill" router (deferred IoC slice — see `.scratch/routing-skill-claim-with-scoped-llm/`).
- Changing the `Skill` trait's `try_dispatch` semantics or the `ResolvedCommand` / `ResolvedPlayable` types.
- Migrating typed arg structs (`StartTimerArgs`, `WeatherQueryArgs`, etc.) out of `radiobox-common`. Those are the wire contract for the `ollama` → skill boundary and stay shared.

## Decisions

### Where the new methods live

Add to the existing `Skill` trait in `crates/radiobox-voice/src/skill.rs`:

```rust
trait Skill<C: SkillContext> {
    // ... existing methods ...
    fn system_prompt_fragment(&self) -> Option<&'static str> { None }
    fn tool_subset(&self) -> Vec<serde_json::Value> { Vec::new() }
}
```

Defaults return empty so closed-vocab skills (`StopEverythingSkill`, `PlaybackControlSkill` if it stays pure regex, etc.) need no change. Adding to the existing trait avoids inventing an `LlmSkill` sub-trait for one slice.

**Alternative considered.** A separate `LlmSkill` trait. Rejected: it would force a dynamic-dispatch downcast in the aggregator and split the registry. Defaults on the main trait are simpler and cost nothing at runtime.

### How the aggregator assembles

`LlmFallthroughSkill::new` takes a slice of `&dyn Skill<OrchestratorContext>` (or a small `LlmAggregate` value built at registration time in `OrchestratorContext::new`). At construction:

1. Build the shared header (preamble + `heard_text` contract) — a small const inside `llm_fallthrough.rs`.
2. Iterate registered skills in registration order, collecting `Some(fragment)` outputs in order, joined with `"\n\n"` (or whatever separator makes the snapshot match).
3. Iterate again, flattening `tool_subset()` outputs into a single `Vec<Value>`.
4. Cache both on the aggregator — they are static for the process lifetime.

The aggregator then passes `system_prompt` and `tools` to a new `ollama::chat(input, cfg, system_prompt, tools)` signature.

**Alternative considered.** Late binding (assemble on every call). Rejected — adds per-call cost for no benefit; the registration is static.

### How `radiobox-voice::intent` changes

`intent(input, cfg)` is currently the public entry point. Two options:

- (A) Keep `intent` as-is and have it consult a process-global registry that `OrchestratorContext::new` populates at startup.
- (B) Push the aggregation up to the orchestrator: `LlmFallthroughSkill` owns the assembled prompt + tools and calls `ollama::chat` directly, bypassing `intent`. `intent` becomes a thin convenience for callers that don't have a skill registry (CLI, tests).

**Chosen: (B).** Reason: (A) leaks aggregator state into `radiobox-voice` as a global, which is the exact anti-pattern this slice is trying to remove. (B) keeps `radiobox-voice` a pure library and locates aggregation where the skill registry already lives (orchestrator). `intent`'s CLI/test callers get a thin compatibility shim: build a fixed registry of today's skills, assemble, call `ollama::chat`. The shim lives in `radiobox-voice` and uses the same trait methods, so it stays in sync automatically.

### Which skills get fragments

Mapping today's `SYSTEM_PROMPT` sections to skills:

| Section in current prompt                                        | Owner skill           |
| ---------------------------------------------------------------- | --------------------- |
| Preamble + `heard_text` contract                                 | aggregator (shared)   |
| `play_live_radio` rule + station-name list                       | `BbcSkill`            |
| `play_audio` rule + literal-title rule + few-shot ("PM" / "MoL") | `BbcSkill`            |
| `search_bbc_sounds` rule                                         | `BbcSkill`            |
| `now_playing` rule                                               | `NowPlayingSkill`     |
| `playback_control` rule                                          | `PlaybackControlSkill`|
| `add_to_shopping_list` rule                                      | `ShoppingListSkill`   |
| `start_timer` / `cancel_timer` / `pause_timer` / `resume_timer`  | `TimerSkill`          |
| `stop_everything` rule (if present)                              | `StopEverythingSkill` |
| `weather_query` rule                                             | `WeatherSkill`        |

Same mapping for `tool_definitions()` entries.

### Snapshot test as the regression gate

A new test in `crates/radiobox-orchestrator/src/skills/router_tests.rs` (or a dedicated `assembly_snapshot_tests.rs`):

```rust
#[test]
fn assembled_prompt_matches_pre_s25_baseline() {
    let assembled = build_test_aggregator().system_prompt();
    let baseline = include_str!("snapshots/system_prompt_pre_s25.txt");
    assert_eq!(assembled, baseline);
}

#[test]
fn assembled_tools_match_pre_s25_baseline() {
    let mut assembled: Vec<_> = build_test_aggregator().tools()
        .into_iter().map(canonicalize_json).collect();
    let mut baseline: Vec<_> = serde_json::from_str(
        include_str!("snapshots/tool_definitions_pre_s25.json")
    ).unwrap();
    assembled.sort_by(|a, b| name(a).cmp(name(b)));
    baseline.sort_by(|a, b| name(a).cmp(name(b)));
    assert_eq!(assembled, baseline);
}
```

The two snapshot files are captured from `main` before this change lands. `canonicalize_json` strips key ordering so JSON-object-equivalent schemas don't fail on serde key reordering.

Prompt comparison is byte-exact. Tools comparison is set-equal (sorted-by-name) since the union doesn't depend on iteration order.

## Risks / Trade-offs

- **Fragment ordering drift.** Gemma is phrasing-sensitive; if the aggregator concatenates fragments in a different order than today's prompt sections, the snapshot test catches it but the writer has to fix ordering before merging. → Mitigation: registration order in `OrchestratorContext::new` is pinned by comment to mirror today's section order; the snapshot test enforces it.

- **`concat!()` whitespace.** Today's `SYSTEM_PROMPT` uses `concat!()` with explicit `\n` and continued-line escapes. Splitting into per-skill `&'static str` fragments will almost certainly produce different leading/trailing whitespace. → Mitigation: define one separator (`"\n\n"`) and have each fragment own its own trailing newline policy; iterate until the snapshot matches byte-for-byte. If unreachable in reasonable effort, fall back to whitespace-normalized comparison (collapse runs of whitespace to single space) and document the deviation in this design.

- **(Resolved 2026-05-13) Snapshot tolerance: whitespace-normalised line-set, not byte-exact.** Byte-exact match is unreachable because the pre-S2.5 `concat!()` wraps long bullets across multiple physical lines (continuation lines with leading whitespace), while per-skill fragments emit each bullet on a single line. The snapshot test (`assembled_prompt_matches_pre_s25_baseline`) joins continuation lines back onto their parent bullet, then compares the set of non-empty whitespace-normalised lines. This catches content drift (added/removed/edited rules) and tolerates only the whitespace + bullet-grouping reshuffles introduced by the split. Eval corpus accuracy parity (task 10.2) is the secondary check that the reshuffle is behaviour-neutral.

- **(Resolved 2026-05-13) Fragment location: `radiobox-common::skill_prompts`, referenced from per-skill files.** Per-skill ownership stays at the API level (each skill returns its own `*_PROMPT_FRAGMENT` constant via `system_prompt_fragment()`), but the constants and tool-schema functions live in `radiobox-common` so that `radiobox_voice::intent` (CLI / eval / tests) can build a default aggregate without depending on `radiobox-orchestrator`. The original "file colocation" goal in design.md was a 90% match; the per-skill API surface is preserved.

- **CLI/test parity.** Callers of `radiobox-voice::intent` (CLI, eval scripts) don't go through `OrchestratorContext`. → Mitigation: ship `intent` as a thin shim that builds a fixed default registry of today's skills and calls the same assembly + `ollama::chat`. Both code paths share the trait methods, so they can't drift.

- **`tool_call_to_command` demux** lives in `radiobox-voice` and maps tool name → `ResolvedPlayable` variant. It stays where it is; moving it into per-skill `parse_tool_call` is an S3 concern (and likely entangles with the IoC slice). For S2.5 the demux is unchanged.

- **`stop_everything` and `now_playing` provenance.** Confirm whether these have LLM tools today or are regex-only — `tool_definitions()` is the source of truth. If they have no schema, their `tool_subset()` stays empty and they don't participate in tool assembly even if they have a regex `try_dispatch`. The snapshot test will reveal any miscategorisation immediately.

- **Spec-level invisibility.** This refactor produces no observable behaviour change, so it touches no spec. That's deliberate — `speech-understanding`'s requirements continue to hold without modification. The "no spec change" is itself the goal.

## Migration Plan

1. Capture pre-change baselines from `main` into `crates/radiobox-orchestrator/src/skills/snapshots/system_prompt_pre_s25.txt` and `tool_definitions_pre_s25.json`. Commit as a separate first commit so reviewers can see the baseline alongside the diff.
2. Add `system_prompt_fragment` and `tool_subset` to `Skill` trait with empty defaults. No skill bodies change yet. Tests still pass.
3. Move `SYSTEM_PROMPT` content into per-skill fragments incrementally — one skill per commit. Snapshot test fails until all fragments are in place; that's expected. Keep the global `SYSTEM_PROMPT` const alive in parallel until the last skill migrates, so the existing call path keeps working.
4. Move `tool_definitions()` entries into per-skill `tool_subset` impls. Same incremental pattern.
5. Add the `LlmAggregate` assembler in `llm_fallthrough.rs`. Wire it through `OrchestratorContext::new`.
6. Change `ollama::chat` signature to take `system_prompt: &str` and `tools: &[Value]`. Update callers.
7. Update `radiobox-voice::intent` to build a default registry and call assembler+chat — keeps CLI/test callers working without orchestrator state.
8. Delete the global `SYSTEM_PROMPT` const and the global `tool_definitions()` function. Snapshot test must be green at this point.
9. Run the eval corpus; pass/fail counts must match the pre-S2.5 baseline. Record the result in this change's commit message.

**Rollback.** Revert the merge commit. The change is contained to three crates and has no schema migrations, no deploy-side changes, no data migrations.

## Open Questions

- **Where exactly does the "preamble + `heard_text` contract" boundary fall?** Read the current `SYSTEM_PROMPT` in detail and draw the line at the last cross-skill rule. Resolve during step 1 of the migration plan.
- **Is `PlaybackControlSkill` LLM-routed today, or pure regex?** [crates/radiobox-orchestrator/src/skills/playback_control.rs](crates/radiobox-orchestrator/src/skills/playback_control.rs) needs a read. If pure regex, it contributes an empty `tool_subset` and an empty `system_prompt_fragment`, and only `BbcSkill` / `TimerSkill` / `ShoppingListSkill` / `WeatherSkill` materially own fragments. Confirm before deciding the mapping table above is exhaustive.
- **Whitespace tolerance.** Default to byte-exact prompt comparison; fall back to whitespace-normalised only if matching exactly costs disproportionate effort. Decide during step 3.
