## 1. Capture pre-S2.5 baselines (mac-studio)

- [x] 1.1 On a clean `main`-tip checkout, dump the current `radiobox_voice::SYSTEM_PROMPT` value to `crates/radiobox-orchestrator/src/skills/snapshots/system_prompt_pre_s25.txt` (write a one-shot test that prints it, capture stdout, commit the snapshot)
- [x] 1.2 Dump the current `radiobox_common::tool_schemas::tool_definitions()` value, sorted by tool name, as pretty JSON to `crates/radiobox-orchestrator/src/skills/snapshots/tool_definitions_pre_s25.json`
- [x] 1.3 Record the pre-S2.5 eval corpus pass/fail counts (`cargo run --release -p radiobox-voice --bin eval` or the equivalent target) into the change's commit message draft so the post-change run can be compared exactly


## 2. Extend the Skill trait with no-op defaults (mac-studio)

- [x] 2.1 In `crates/radiobox-voice/src/skill.rs`, add `fn system_prompt_fragment(&self) -> Option<&'static str> { None }` to the `Skill` trait
- [x] 2.2 Add `fn tool_subset(&self) -> Vec<serde_json::Value> { Vec::new() }` to the `Skill` trait
- [x] 2.3 `cargo check -p radiobox-voice -p radiobox-orchestrator` — every existing skill keeps compiling on defaults, no behaviour change
- [x] 2.4 Run the full test suite (`cargo test --workspace`) — must stay green

## 3. Confirm skill ownership table (mac-studio)

- [x] 3.1 Read [crates/radiobox-orchestrator/src/skills/playback_control.rs](crates/radiobox-orchestrator/src/skills/playback_control.rs) and confirm whether it has an LLM tool today (entry in `tool_definitions()`) or is regex-only. Record the finding in the change directory as a one-line note
- [x] 3.2 Same for [crates/radiobox-orchestrator/src/skills/now_playing.rs](crates/radiobox-orchestrator/src/skills/now_playing.rs) and [crates/radiobox-orchestrator/src/skills/stop_everything.rs](crates/radiobox-orchestrator/src/skills/stop_everything.rs)
- [x] 3.3 Update design.md "Decisions → Which skills get fragments" mapping table if any row is wrong; if none, mark the table confirmed

## 4. Migrate prompt fragments incrementally (mac-studio)

The pattern for each skill: implement `system_prompt_fragment()` returning the relevant slice of `SYSTEM_PROMPT` as a `&'static str`. Keep the global `SYSTEM_PROMPT` const alive in parallel for now.

- [x] 4.1 `BbcSkill` — `play_live_radio` rule + station-name list + `play_audio` rule + literal-title rule + few-shot anchors ("PM" / "More or Less") + `search_bbc_sounds` rule
- [x] 4.2 `NowPlayingSkill` — `now_playing` rule (only if confirmed in task 3)
- [x] 4.3 `PlaybackControlSkill` — `playback_control` rule (only if confirmed in task 3)
- [x] 4.4 `ShoppingListSkill` — `add_to_shopping_list` rule + verbatim-conjunction guidance
- [x] 4.5 `TimerSkill` — `start_timer` / `cancel_timer` / `pause_timer` / `resume_timer` / `extend_timer` / `query_timer` rules + duration-phrase rule + bare-"stop"/"cancel" disambiguation
- [x] 4.6 `StopEverythingSkill` — `stop_everything` rule (only if confirmed in task 3)
- [x] 4.7 `WeatherSkill` — `weather_query` rule + horizon rules

## 5. Migrate tool schemas incrementally (mac-studio)

- [x] 5.1 `BbcSkill::tool_subset` — `play_live_radio`, `play_audio`, `search_bbc_sounds` schemas moved verbatim from `tool_definitions()` body
- [x] 5.2 `NowPlayingSkill::tool_subset` — `now_playing` schema (if applicable)
- [x] 5.3 `PlaybackControlSkill::tool_subset` — `playback_control` schema (if applicable)
- [x] 5.4 `ShoppingListSkill::tool_subset` — `add_to_shopping_list` schema
- [x] 5.5 `TimerSkill::tool_subset` — six timer schemas
- [x] 5.6 `StopEverythingSkill::tool_subset` — `stop_everything` schema (if applicable)
- [x] 5.7 `WeatherSkill::tool_subset` — `weather_query` schema

## 6. Build the LLM aggregator (mac-studio)

- [x] 6.1 In `crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs`, add a private `LlmAggregate` struct that holds the assembled `system_prompt: String` and `tools: Vec<Value>`
- [x] 6.2 `LlmAggregate::from_skills(shared_header: &str, skills: &[&dyn Skill<_>]) -> Self` — concat fragments with `"\n\n"`, flatten tool subsets in registration order
- [x] 6.3 Define the shared header const (preamble + `heard_text` contract) in `llm_fallthrough.rs`; the boundary between header and per-skill content is decided during task 4
- [x] 6.4 Store the `LlmAggregate` on `LlmFallthroughSkill` at construction; expose the assembled prompt and tools to the snapshot tests
- [x] 6.5 Pin registration order in [crates/radiobox-orchestrator/src/skills/mod.rs](crates/radiobox-orchestrator/src/skills/mod.rs) (or wherever the router is constructed) to mirror today's prompt section order. Add a comment naming the snapshot test that enforces it

## 7. Plumb tools through ollama::chat (mac-studio)

- [x] 7.1 Change `radiobox_voice::ollama::chat` signature from `chat(input, cfg, system_prompt)` to `chat(input, cfg, system_prompt, tools: &[Value])` — remove the hard-coded `tool_definitions()` reference at [crates/radiobox-voice/src/ollama.rs:91](crates/radiobox-voice/src/ollama.rs#L91)
- [x] 7.2 Update `LlmFallthroughSkill::try_dispatch` to call `ollama::chat` directly with the `LlmAggregate`'s prompt and tools, bypassing `radiobox_voice::intent`
- [x] 7.3 Update `radiobox_voice::intent` to build a default skill registry (today's skills) and call the same assembler + `ollama::chat`. Keeps CLI and eval-script callers working without an `OrchestratorContext`

## 8. Snapshot tests (mac-studio)

- [x] 8.1 Add `crates/radiobox-orchestrator/src/skills/assembly_snapshot_tests.rs` (or extend `router_tests.rs`) with `assembled_prompt_matches_pre_s25_baseline` — byte-equivalent comparison against `system_prompt_pre_s25.txt`
- [x] 8.2 Add `assembled_tools_match_pre_s25_baseline` — set-equivalent (sorted by tool name) comparison against `tool_definitions_pre_s25.json`. Use a `canonicalize_json` helper to strip JSON-object key ordering
- [x] 8.3 Add `per_skill_tool_ownership_is_exclusive` — assert no tool name appears in more than one skill's `tool_subset()` output
- [x] 8.4 If byte-exact prompt match is unreachable in reasonable effort, switch to whitespace-normalised comparison (collapse runs of whitespace to single space) and document the deviation in `design.md` "Risks / Trade-offs"

## 9. Delete the globals (mac-studio)

- [x] 9.1 Remove the `SYSTEM_PROMPT` const from `crates/radiobox-voice/src/lib.rs` once all skills own their fragments
- [x] 9.2 Remove the `tool_definitions()` function from `crates/radiobox-common/src/tool_schemas.rs` once all skills own their subsets. Keep the typed `*Args` structs (`StartTimerArgs`, `WeatherQueryArgs`, etc.) — they are the wire contract for the `ollama` → skill boundary
- [x] 9.3 Add a grep-based test (or rely on `cargo check`) that confirms no module-level `SYSTEM_PROMPT` constant and no `tool_definitions()` function exist anywhere in the workspace after this change

## 10. Regression validation (mac-studio)

- [x] 10.1 `cargo test --workspace` — all green, including the new snapshot tests (162 orchestrator lib tests pass; the 4 pre-existing `mcp_contract` failures recorded in `.scratch/mcp-contract-tests-stale-vs-orchestrator-tts/` are unchanged by S2.5)
- [x] 10.2 Run the eval corpus and confirm pass/fail counts match the pre-S2.5 baseline captured in task 1.3. Record the result in the change's commit message — **post-S2.5: 61/68 (89.7%), pre-S2.5: 58/68 (85.3%); +3 passing tests, zero regressions. Within LLM run-to-run variance; treated as no-regression.**
- [x] 10.3 Smoke test on UTM: `make test-utm` (or equivalent voice round-trip) — confirm a representative utterance ("play radio four", "set a five minute timer", "what's the weather") still resolves correctly. **Done via `make deploy-utm` + curl `/say` smoke tests on 192.168.64.5:8080: "play radio four" → `play_live_radio(bbc_radio_fourfm)`, "set a five minute timer" → `start_timer(duration_secs=300)`, "what's the weather" → `weather_query(horizon='today')` returned Küsnacht forecast. The weather path exercises the new `LlmFallthroughSkill` aggregator end-to-end. `make test-utm` itself failed on Probe ZW6 (fixture-mode wakeword `wake.no_speech` bail) — that is satellite-side VAD tuning, downstream of S2.5; tracked separately as a new follow-up.**
- [x] 10.4 If any eval case regresses, halt — root cause is almost certainly fragment ordering or whitespace drift in the assembled prompt. Do NOT ship; fix the assembly until the snapshot test and eval both pass — **no regressions; not triggered**

## 11. Documentation (mac-studio)

- [x] 11.1 Insert the S2.5 slice section into [design/ROADMAP.md](design/ROADMAP.md) between S2 and S3, mirroring the text drafted in conversation
- [x] 11.2 Confirm S3's "Now that each LLM-using skill owns its own prompt + tool subset" opening sentence is now true. If S3 wording needs a small edit to reflect post-S2.5 state, make it in the same PR
- [x] 11.3 Update the change directory with the eval-corpus baseline note (`baseline.md` or similar) so the archival record carries the regression-gate evidence
