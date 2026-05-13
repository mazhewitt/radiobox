## 1. Pre-flight audits (mac-studio)

- [x] 1.1 Audit `PlaybackAction` runtime enum at [crates/radiobox-voice/src/types.rs:70-80](crates/radiobox-voice/src/types.rs#L70-L80) — **confirmed**: seven variants `Pause, Resume, Stop, VolumeUp, VolumeDown, Next, Previous` with `#[serde(rename_all = "snake_case")]`. Wire values: `pause`, `resume`, `stop`, `volume_up`, `volume_down`, `next`, `previous`. No `Skip` variant exists. Skip task 1.4 — answered by this audit
- [x] 1.2 Audit `PlaybackControlArgs::action` type in [crates/radiobox-common/src/tool_schemas.rs](crates/radiobox-common/src/tool_schemas.rs) — **typed enum with 3 variants** (`Pause`/`Resume`/`Stop`), `#[serde(rename_all = "snake_case")]`. **Must widen to 7** when schema widens. Recorded in `pre-flight-audit.md`
- [x] 1.3 Audit `dispatch_resolved` in [crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs](crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs) and [crates/radiobox-orchestrator/src/skills/playback_control.rs](crates/radiobox-orchestrator/src/skills/playback_control.rs) — **three gaps found** (dispatch_playback rejects 4 of 7 variants; execute_playback_control only handles 3; resolver has no volume/next/previous methods). **Resolution: graceful envelope** per design.md mitigation. Recorded in `pre-flight-audit.md`
- [x] 1.4 Resolve `next` vs `skip` synonymy — **answered by task 1.1**: no `Skip` variant in `PlaybackAction`. Schema enum lists `next` only; prompt fragment mentions "skip" as a trigger phrase the model maps to `next`
- [ ] 1.5 Confirm Ollama's OpenAI-compat layer is deterministic at `temperature=0` for `gemma4:e4b` — run the existing eval corpus twice back-to-back on Mac Studio and record whether the pass/fail counts match exactly. If non-deterministic, plan for N=3 runs per eval-matrix arm. Record in `pre-flight-audit.md`

## 2. Capture pre-S3 baseline (mac-studio)

- [ ] 2.1 On a clean `main`-tip checkout (post-S2.5), run the 68-utterance eval corpus on Mac Studio with `gemma4:e4b` warm. Record `passed/total` in `eval-matrix.md` as the `baseline` arm. Reference: post-S2.5 baseline was 61/68 (89.7%) per the S2.5 archive — confirm this still holds today
- [ ] 2.2 Capture the assembled prompt and tool list as they exist post-S2.5 to `baseline-prompt.txt` and `baseline-tools.json` in the change directory, so the S3 diffs are reviewable side-by-side

## 3. Build the eval-matrix harness (mac-studio)

- [x] 3.1 Add a variant switch — environment variable `RADIOBOX_SKILL_PROMPTS_VARIANT={baseline,new}` in [crates/radiobox-common/src/skill_prompts.rs](crates/radiobox-common/src/skill_prompts.rs). Read at construction time of `default_intent_prompt()` / `default_intent_tools()`. Default to `baseline` so production paths are unaffected
- [x] 3.2 Stage the `new` prompt fragments and tool schemas as `*_PROMPT_FRAGMENT_NEW` consts and `*_tools_new()` functions alongside the existing ones, so both variants ship in the binary during the matrix run. Mark them `#[doc(hidden)]` — they don't escape the eval flow
- [x] 3.3 Update [crates/radiobox-voice/tests/eval_corpus.rs](crates/radiobox-voice/tests/eval_corpus.rs) (or add a sibling test) that runs the corpus four times with the four matrix combinations of `RADIOBOX_SKILL_PROMPTS_VARIANT` × an analogous `RADIOBOX_TOOL_SCHEMAS_VARIANT`. Print a 4-row summary table to stdout

## 4. Draft the new prompt fragments (mac-studio)

The diet rules per design.md "Decisions → What 'diet' means per skill":

- [x] 4.1 `BBC_PROMPT_FRAGMENT_NEW` — keep the three tool-selection bullets and ALL six "Hard examples" few-shot anchors verbatim ("PM", "More or Less", "In Our Time", "The Food Programme", "Today", "Start the Week"). Drop nothing from the few-shot block. Drop only the cross-skill "Never refuse" sentence (now moves to SHARED_HEADER)
- [x] 4.2 `PLAYBACK_CONTROL_PROMPT_FRAGMENT_NEW` — one bullet per wire action with human trigger phrases. The bullets emit the snake_case wire value, not the trigger word: "pause / pause it" → `pause`; "resume / continue" → `resume`; "stop / halt" → `stop`; "louder / turn it up" → `volume_up`; "quieter / turn it down" → `volume_down`; "next / skip" → `next`; "previous / back / go back" → `previous`. No cross-skill rules
- [x] 4.3 `NOW_PLAYING_PROMPT_FRAGMENT_NEW` — unchanged (one line, already minimal)
- [x] 4.4 `SHOPPING_LIST_PROMPT_FRAGMENT_NEW` — keep the bullet + the three "verbatim conjunction" examples; drop the cross-skill "do NOT split into multiple tool calls" sentence (the schema description already covers it)
- [x] 4.5 `TIMER_PROMPT_FRAGMENT_NEW` — keep all timer rules + the timer-set / cancel / pause / resume / extend / query examples. **Drop** the `stop_everything` examples (`'stop everything' → stop_everything()`, `'shut up' → stop_everything()`) — those move to `STOP_EVERYTHING_PROMPT_FRAGMENT_NEW`. Drop the "object 'timer' MUST be present" rule (now in SHARED_FOOTER)
- [x] 4.6 `STOP_EVERYTHING_PROMPT_FRAGMENT_NEW` — keep the existing bullet and ADD the two examples relocated from `TIMER_PROMPT_FRAGMENT`. Result: one bullet + two examples
- [x] 4.7 `WEATHER_PROMPT_FRAGMENT_NEW` — keep the bullet, the horizon-selection rules, and ALL examples (the model needs them to distinguish `today` / `tomorrow` / `this_week`). No diet changes — weather already isolated

## 5. Draft the new SHARED_HEADER / SHARED_FOOTER (mac-studio)

- [x] 5.1 `SHARED_HEADER_NEW` — preamble + "Never refuse such a request, even if the title sounds like a phrase or a number." (relocated from `BBC_PROMPT_FRAGMENT`) + "Tool selection:"
- [x] 5.2 `SHARED_FOOTER_NEW` — keep the four bullet "Critical disambiguation" rules (bare stop / pause / resume / timer-object) verbatim. Keep "Preserve British English spelling". Keep the wake-phrase "hey jarvis" rule. **Keep** the "Always populate `heard_text`" rule (mandatory per design.md `heard_text` resolution — reframed as a parse-fidelity self-check, so the instruction is more important, not less). **Drop** the "For requests clearly outside the supported tools, refuse..." rule per the spec's REMOVED Requirement

## 6. Draft the new tool schemas (mac-studio)

- [x] 6.1 `playback_control_schema_new()` — widen the `action` enum to `["pause","resume","stop","louder","quieter","next","previous"]`. Trim the description from the current 5-line paragraph to one line: "Control playback already in progress."
- [x] 6.2 All tool schemas — `heard_text` STAYS in the `required` array for every tool (mandatory per design.md `heard_text` resolution). Keep its `properties` entry; trim its per-tool description to one short clause ("Your transcription of the utterance.") if it carries longer prose today. Where the schema description carries downstream-implementation prose ("The downstream resolver maps this to...", "the orchestrator fetches the structured forecast..."), trim to a one-line action statement
- [x] 6.3 Per-param descriptions reduced to one short clause. Examples: `station` → "Station name as the user said it.", `name` → "Programme name as the user said it.", `duration_secs` → "Duration in seconds.", `delta_secs` → "Seconds to add.", `horizon` → "Forecast window."

## 7. Run the eval matrix (mac-studio)

- [ ] 7.1 Warm `gemma4:e4b` on Mac Studio via the existing keep-alive ping; confirm warm by running a single utterance through `/say`
- [ ] 7.2 Run the four matrix arms via `cargo test -p radiobox-voice --test eval_corpus -- --ignored --nocapture`, capturing stdout for each. If task 1.5 determined non-determinism, run each arm 3 times and average
- [ ] 7.3 Record results in `eval-matrix.md` as a 4-row table with columns `arm`, `prompt`, `schemas`, `passed`, `total`, `pct`, `regressions vs baseline`
- [ ] 7.4 List the specific utterances that regressed in each arm vs `baseline` (which utterance, which arm, what the model emitted vs expected). This is the diagnostic input for task 8

## 8. Pick the winner (mac-studio)

- [ ] 8.1 Apply the decision rule: ship the arm with the highest pass rate; tie-break on smallest prompt + smallest schema body. Record the chosen arm and rationale in `eval-matrix.md`
- [ ] 8.2 If P+S wins → proceed with both diets. If P-only wins → ship the prompt diet, revert the schema diet (but still ship the `playback_control` enum widening, which is a correctness fix independent of the diet). If S-only wins → ship the schema diet, revert the prompt diet (but still ship the SHARED_FOOTER refuse-rule removal, which is correctness-motivated). If baseline wins → STOP, do not ship the diet; ship only the `playback_control` enum widening as a standalone follow-up
- [ ] 8.3 If a single utterance regressed but pass rate held or improved, investigate the regression and decide: accept it (note in commit message), or patch the winning configuration (e.g. restore one few-shot anchor) and re-run that arm

## 9. Collapse the variant switch into the shipped configuration (mac-studio)

- [ ] 9.1 Replace the existing `*_PROMPT_FRAGMENT` consts and `*_tools()` functions with the winning variant's content. Delete the `*_NEW` consts and the variant switch
- [ ] 9.2 Update `SHARED_HEADER` and `SHARED_FOOTER` to the winning configuration
- [ ] 9.3 Remove the `RADIOBOX_SKILL_PROMPTS_VARIANT` env var and `RADIOBOX_TOOL_SCHEMAS_VARIANT` env var handling from `default_intent_prompt()` / `default_intent_tools()`
- [ ] 9.4 If the schema-enum widening for `playback_control` ships, update `PlaybackControlArgs::action` in [crates/radiobox-common/src/tool_schemas.rs](crates/radiobox-common/src/tool_schemas.rs) per task 1.2's audit

## 10. Update the snapshot tests (mac-studio)

- [ ] 10.1 The S2.5 snapshot test `assembled_prompt_matches_pre_s25_baseline` in [crates/radiobox-orchestrator/src/skills/assembly_snapshot_tests.rs](crates/radiobox-orchestrator/src/skills/assembly_snapshot_tests.rs) is REPLACED. Delete it and the `system_prompt_pre_s25.txt` / `tool_definitions_pre_s25.json` snapshots
- [x] 10.2 Keep `per_skill_tool_ownership_is_exclusive` and `pre_s25_globals_are_removed_from_workspace` — they guard structure, not content
- [x] 10.3 Add a new test `playback_control_schema_matches_runtime_enum` asserting the schema `action` enum is set-equal to `["pause","resume","stop","volume_up","volume_down","next","previous"]` — the snake_case serialisation of every `PlaybackAction` variant
- [x] 10.4 Add a new test `heard_text_is_required_in_every_tool_schema` asserting `heard_text` appears in every tool's `required` array AND in its `properties`. Guard against accidental drops during future diet work
- [x] 10.5 Add `per_skill_fragments_contain_no_cross_skill_tool_names` — for each per-skill fragment, assert it does not contain any other skill's tool name as a substring (with an allowlist for SHARED_FOOTER's disambiguation block)

## 11. Parse-fidelity self-check signal (mac-studio)

`heard_text` stays mandatory; this section wires up the self-check use that the design.md `heard_text` resolution promises.

- [x] 11.1 No activations-buffer schema changes required. `intent.heard_text` remains NOT NULL. Confirm by reading [crates/radiobox-orchestrator/src/activations/](crates/radiobox-orchestrator/src/activations/) — record in the commit message that no migration was needed
- [x] 11.2 In the eval-corpus harness, alongside the existing pass/fail tally, compute and print a `heard_text` parse-fidelity score per arm: for each utterance, compute Levenshtein distance between `heard_text` and the corpus ground-truth text (case-folded, punctuation-stripped). Report mean distance + count of utterances where distance > N (pick N empirically — start with 3). This is a diagnostic, not a ship gate
- [ ] 11.3 Note in `eval-matrix.md` whether `heard_text` parse-fidelity correlates with tool-pick accuracy (e.g. do regressed utterances also have high edit distance?). This is qualitative; if a strong signal emerges, write a `.scratch/` follow-up to use it as a triage column in activations

## 12. Regression validation (mac-studio)

- [ ] 12.1 `cargo test --workspace` — all green, including the new tests in task 10
- [ ] 12.2 Re-run the eval corpus against the shipped configuration — confirm the pass rate matches the winning arm's number from task 7
- [ ] 12.3 Smoke on UTM via `make deploy-utm` + curl `/say` for the three S2.5 utterances ("play radio four" → `play_live_radio`, "set a five minute timer" → `start_timer`, "what's the weather" → `weather_query`) PLUS two new playback_control utterances ("louder", "next" or "skip") to exercise the widened enum end-to-end
- [ ] 12.4 If any S2.5 utterance regresses, halt. Root cause is almost certainly an over-trimmed BBC fragment. Restore the relevant rule and re-run

## 13. Documentation (mac-studio)

- [ ] 13.1 Update [design/ROADMAP.md](design/ROADMAP.md) S3 section to reflect what shipped (which arm won, what was kept vs cut). Note that `heard_text` was kept mandatory and reframed as a parse-fidelity self-check signal
- [ ] 13.2 Update or remove the `.scratch/silent-prose-refusal-bug` follow-up if SHARED_FOOTER refuse-rule removal resolves it. Reference: [memory: gemma4:e4b refuses audio with "I cannot help with that"]
- [ ] 13.3 Update the memory entry once the prose-refusal pattern is confirmed gone (or note that it persists for a different reason — distinguish "refuse-rule" from "silent prose" failure modes)
- [ ] 13.4 Archive the change directory artifacts (`pre-flight-audit.md`, `eval-matrix.md`, `baseline-prompt.txt`, `baseline-tools.json`) — they are the post-mortem record for the diet decision
