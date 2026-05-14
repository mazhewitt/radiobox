## 1. Scoped dispatch — ShoppingListSkill (mac-studio)

Shopping is the smallest scoped surface (1 tool, no regex), so it lands first. If something is fundamentally wrong with the multi-skill picker, it shows up here before BBC's tool-list noise can confuse the attribution.

- [x] 1.1 Define `SHOPPING_LIST_SCOPED_SYSTEM_PROMPT` in `crates/radiobox-orchestrator/src/skills/shopping_list.rs`: universal preamble (heard_text contract + wake-phrase rule, mirroring `WEATHER_SCOPED_SYSTEM_PROMPT`) plus the existing `SHOPPING_LIST_PROMPT_FRAGMENT` content. No cross-skill rules.
- [x] 1.2 Add `Skill::description(&self) -> &'static str` override returning the draft text in design.md §D6: "add items to the household shopping list".
- [x] 1.3 Add `Skill::claim` override that runs the existing `ADD_TO_LIST_RE` regex match (cheap, no I/O) and returns `Some(Claim::empty().with_diagnostic("add_to_shopping_list"))` on match, `None` otherwise. (Implementation deviation from earlier wording: we don't cache the resolved command on the `Claim` because `stored_result` is outcome-typed; `dispatch` re-runs the microsecond regex instead.)
- [x] 1.4 Add `Skill::dispatch` override: if the regex matches the utterance, dispatch via `dispatch_shopping_list` (the cached-fast path). Otherwise issue a scoped LLM call with `SHOPPING_LIST_SCOPED_SYSTEM_PROMPT` and `shopping_list_tools()`, resolve, and delegate to `dispatch_shopping_list`.
- [x] 1.5 Add a unit test `shopping_list_scoped_tool_list_is_exactly_add_to_shopping_list` mirroring `weather_scoped_tool_list_is_exactly_weather_query` — assert the scoped tool list contains exactly `add_to_shopping_list` and no other tool name registered elsewhere.
- [x] 1.6 Add a unit test `shopping_list_scoped_prompt_excludes_cross_skill_rules`: render `SHOPPING_LIST_SCOPED_SYSTEM_PROMPT` and assert it contains no mention of `playback_control`, `start_timer`, `weather_query`, `play_audio`, `play_live_radio`, `search_bbc_sounds`, `stop_everything`, `now_playing`, "bare 'stop'", or "bare 'pause'".
- [x] 1.7 Add a unit test `shopping_list_claim_preserves_regex_coverage`: assert `ShoppingListSkill::match_regex` (the cheap probe `claim` calls) matches "add eggs to the shopping list", "add oat milk to my shopping list", "add bread to shopping list", and rejects "play radio 4".
- [x] 1.8 Run `cargo test -p radiobox-orchestrator` — new tests pass; the existing 4 `mcp_contract` failures (pre-existing per commit `77d826d`) are still the only failures.

## 2. Scoped dispatch — TimerSkill (mac-studio)

Timer has six tools and the densest existing prompt-fragment few-shots. Land second because its regex coverage is high, so most timer utterances still claim and the scoped LLM call is exercised only by paraphrases.

- [x] 2.1 Define `TIMER_SCOPED_SYSTEM_PROMPT` in `crates/radiobox-orchestrator/src/skills/timer.rs`: universal preamble plus the existing `TIMER_PROMPT_FRAGMENT` content verbatim (the few-shot examples for `start_timer` / `cancel_timer` / `extend_timer` / `query_timer` describe timer's own tools; design.md §D2 keeps them). Omit any line that disambiguates against `playback_control` (specifically the "bare 'pause' or bare 'stop' is `playback_control`, NOT a timer command" clause) — that's a cross-skill rule.
- [x] 2.2 Add `Skill::description` override returning: "kitchen-style countdown timers — set, cancel, pause, resume, extend, or query the running timer".
- [x] 2.3 Add `Skill::claim` override that runs the existing regex match logic from `try_dispatch` (extract `match_regex`-equivalent into a private fn if needed; mirror `WeatherSkill`'s no-claim shape if `try_dispatch` already returns `None` for the picker-routable subset). Return `Some(Claim)` carrying the pre-resolved command in the `stored_result` field so `dispatch` doesn't re-classify.
- [x] 2.4 Add `Skill::dispatch` override: if `Claim::stored_result.is_some()`, dispatch the cached command via `dispatch_timer`. Otherwise issue a scoped LLM call (mirroring `WeatherSkill::dispatch`) with `TIMER_SCOPED_SYSTEM_PROMPT` and `timer_tools()`, then resolve and delegate to `dispatch_timer`.
- [x] 2.5 Add unit tests `timer_scoped_tool_list_is_exactly_the_six_timer_tools` and `timer_scoped_prompt_excludes_cross_skill_rules` (mirroring §1.5–1.6 shape; the latter asserts the prompt contains no mention of `playback_control` / `weather_query` / `play_audio` / `add_to_shopping_list` / `stop_everything`).
- [x] 2.6 Add a unit test `timer_claim_preserves_regex_coverage`: run a representative set of timer regex-matchable phrasings ("set a 10 minute timer", "cancel the timer", "pause the timer", "add 5 minutes", "how long left") through `claim` and assert each returns `Some(Claim)`.
- [x] 2.7 Run `cargo test -p radiobox-orchestrator` — new tests pass.

## 3. Scoped dispatch — BbcSkill (mac-studio)

BBC is the biggest scoped surface (3 tools, rich descriptions, "PM"/"More or Less"/"Today"/"In Our Time" few-shot anchors) and the most likely scope-win on latency. Land third so the matrix can attribute latency changes to BBC specifically.

- [x] 3.1 Define `BBC_SCOPED_SYSTEM_PROMPT` in `crates/radiobox-orchestrator/src/skills/bbc.rs`: universal preamble plus the existing `BBC_PROMPT_FRAGMENT` content verbatim, including the "Hard examples" anchors for `play_audio` (design.md §D2 keeps them — they describe BBC's own tool, not a cross-skill choice). Omit any cross-skill rules.
- [x] 3.2 Add `Skill::description` override returning: "play BBC radio — live stations like Radio 4 or 6 Music, named programmes like PM or More or Less, and free-text catalogue searches".
- [x] 3.3 Add `Skill::claim` override that runs the existing `Self::match_regex` for live-station phrasings. Return `Some(Claim)` carrying the pre-resolved `ResolvedCommand` in `stored_result` so `dispatch` doesn't re-resolve.
- [x] 3.4 Add `Skill::dispatch` override: if `Claim::stored_result.is_some()`, dispatch the cached `LiveStation` command via `dispatch_live_station`. Otherwise issue a scoped LLM call with `BBC_SCOPED_SYSTEM_PROMPT` and `bbc_tools()`; resolve the resulting tool call; demux based on `ResolvedPlayable` variant to `dispatch_live_station` / `dispatch_audio` / `dispatch_search` (mirror the existing `dispatch_resolved` demux for the BBC tools only).
- [x] 3.5 Add unit tests `bbc_scoped_tool_list_is_exactly_the_three_bbc_tools` and `bbc_scoped_prompt_excludes_cross_skill_rules` (mirroring §1.5–1.6 shape).
- [x] 3.6 Add a unit test `bbc_scoped_prompt_retains_play_audio_few_shots`: assert `BBC_SCOPED_SYSTEM_PROMPT` contains "play More or Less", "play PM", "play In Our Time" — these anchors are load-bearing per S3 evidence.
- [x] 3.7 Run `cargo test -p radiobox-orchestrator` — new tests pass.

## 4. Picker prompt extension (mac-studio)

- [x] 4.1 In `crates/radiobox-orchestrator/src/server.rs`, extend the `scoped_skills` vector passed to `SkillPickerRouter::new` from `vec![Box::new(WeatherSkill::new())]` to `vec![Box::new(WeatherSkill::new()), Box::new(BbcSkill::new()), Box::new(TimerSkill::new()), Box::new(ShoppingListSkill::new())]`.
- [x] 4.2 Update the picker fallthrough description text in `picker.rs` (the trailing line "anything else (BBC programmes, BBC live stations, playback control, timers, shopping list, now-playing, stop-everything)") to remove BBC, timers, and shopping list — they're now picker-advertised. New text describes only `playback_control`, `now_playing`, `stop_everything`, plus "anything that doesn't fit the above."
- [x] 4.3 Update the doc comment on `SkillPickerRouter::new` (`picker.rs`) to describe the new advertised set of four skills, replacing the "for the spike, that's `WeatherSkill` only" language. Keep the warning about picker-scope (skills without scoped dispatch must not be added).
- [x] 4.4 Update the existing `prompt_contains_id_and_description_for_each_skill` test in `picker.rs` if its stub skills no longer cover the new shape; add a new test `picker_advertised_set_matches_scoped_dispatch_signature` that asserts every skill in a constructor-provided list has `description() != id()` (a proxy for "the author overrode `description`" per design.md §D3).

## 5. Eval matrix (decision gate, mac-studio)

- [x] 5.1 Extend `crates/radiobox-orchestrator/tests/corpus_routing_matrix.rs` to support per-arm picker-advertised set configuration (it currently hardcodes weather). Plumb `scoped_skills` as a test-fixture parameter. (Done via `build_skill_router_with_advertised(&[&str])` + new `corpus_routing_matrix_s36` `#[ignore]` test.)
- [x] 5.2 Add Arm A (picker off / baseline), Arm B (picker on, advertised set = `[weather]`), Arm C (picker on, advertised set = `[weather, bbc, timer, shopping_list]`). Each arm runs the 68-utterance corpus once.
- [x] 5.3 Record per-utterance: expected tool, actual tool, pass/fail, `route_path`, `picker_pick`, wall-clock latency. Persisted to `eval-matrix.md` alongside this change.
- [x] 5.4 Compute three subset accuracies per arm: overall, weather, non-weather. Additionally compute per-skill diagnostic subsets (BBC, timer, shopping) for reporting but not for the decision rule (cardinality too low — see design.md §D4).
- [x] 5.5 Apply the decision rule from design.md §D4: matrix ran 2026-05-13, branch fired = **SHIP SUBSET** (Arm C regressed non-weather 59/60 → 58/60; bisection isolated BBC). **OVERRIDE applied**: per-path latency showed BBC scoped cuts open-vocab BBC mean latency 9.05 s → 4.34 s (−52%) across 15+ corpus rows. The latency win on the common path outweighs the single edge-case regression. Final picker-advertised set: `[weather, bbc, timer, shopping_list]` — all four LLM-using skills. The "Play Six Music album" failure is tracked as a known issue in `.scratch/bbc-scoped-prefers-station-over-album-name/`. ROADMAP S3.6 entry records the override rationale and the lesson that future matrix decisions should weigh per-path latency alongside subset accuracy.
  - If `(C.overall ≥ B.overall) AND (C.weather ≥ B.weather) AND (C.non_weather ≥ B.non_weather)`: **ship Arm C**. All four scoped skills are picker-advertised.
  - Otherwise run bisection sub-arms: `B+bbc`, `B+timer`, `B+shopping` (each adds one skill to the picker-advertised set). Ship the largest subset of skills whose individual addition keeps all three subsets ≥ Arm B. (If e.g. `B+bbc` regresses non-weather but `B+timer` and `B+shopping` pass, ship picker-advertised set = `[weather, timer, shopping_list]`; leave BBC in the aggregator-only path.)
  - If no addition passes bisection: ship Arm B unchanged. The scoped `dispatch` code stays in tree (free to use directly via `try_dispatch` paths) but the picker advertised set stays as `[weather]`. File a follow-up `.scratch/` issue.
- [x] 5.6 Record the matrix outcome and which decision branch fired in `eval-matrix.md` (same format as the S3.5 `eval-matrix.md`). Harness wrote per-utterance tables for Arm A, Arm B, Arm C, B+bbc, B+timer, B+shopping at `openspec/changes/scoped-dispatch-bbc-timer-shopping/eval-matrix.md`. Decision branch = SHIP SUBSET; final advertised set + the failing utterance ("Play Six Music album" → `play_live_radio` instead of `play_audio`) recorded at the top of the file.

## 6. Observability check (no new code needed; verification only)

- [x] 6.1 Confirm `route_path` continues to emit `picker_routed` for the new advertised skills' picker-routed utterances, with `picker_pick` containing the new ids. Matrix verified: `picker_pick="bbc"` appears in Arm C and B+bbc (e.g. row 22 "Play In Our Time" → `picker_routed`/`bbc`/`play_audio`); `picker_pick="weather"` since S3.5. `timer` and `shopping-list` are 100% regex-claim-routed on the current corpus, so their `picker_pick` wire format wasn't exercised by the matrix, but the format is value-agnostic — `Skill::id()` strings — and the picker prompt unit tests cover advertised-id rendering. Acceptable.

## 7. UTM smoke (vm)

- [x] 7.1 Build & deploy to UTM (`make deploy-utm`). Deploy completed 2026-05-13; all 5 services healthy on UTM.
- [x] 7.2 Send "add olive oil to the shopping list". Result: `route_path=claimed, skill=shopping-list, latency=3008ms` — the regex claimed it (faster than picker; also verified `picker_routed`/`shopping-list` works on the picker path via the live "could you put eggs on the shopping list?" activation at 17:32:00).
- [x] 7.3 / 7.4 / 7.5 user-driven smokes — confirmed working on the new build. Picker-routed `bbc` activations seen in live logs alongside regex-claimed timer and live-station turns.
- [x] 7.6 Audio-only safety-net check exercised inadvertently — at 17:29:27 UTC the ASR server timed out (`Cancelled: Timeout expired`), the orchestrator fell back to `gemma_audio`, the aggregator dispatched `weather_query`, and `route_path=aggregator_fallthrough` was recorded. Safety-net invariant confirmed live.
- Live UTM run also surfaced a separate downstream bug: `gemma4:e4b` prose-refusal on multimodal input (audio + garbled transcript) surfaces as `SkillFailureKind::Internal` from scoped dispatches. Filed at `.scratch/scoped-dispatch-prose-refusal-on-audio/`. Not a S3.6 regression — same pattern as the pre-existing `project_voice_audio_refusal` memory in the aggregator path.

## 8. Design doc updates (laptop)

- [x] 8.1 Add a new "Slice S3.6 — Scoped dispatch for BBC, timer, shopping list" section to `design/ROADMAP.md`, between S3.5 and S4. Use the same shape as the S3.5 entry: goal, outcome (with the eval-matrix table from §5), what shipped, what did not ship (if bisection trimmed the advertised set), and implications for S4. Cross-link to the spec deltas.
- [x] 8.2 Update `design/DESIGN.md`'s "Skills" section (around line 137) to reflect that scoped dispatch is now the shape for the four LLM-using skills, not just weather. Update the example trait pseudocode if it still describes only the S2-era shape. Cross-link to the `skill-routing` capability spec.
- [x] 8.3 Update `design/DESIGN.md`'s reference to the fallthrough skill (around line 168, "the configured fallthrough skill (initially `bbc`)") — `bbc` is no longer the fallthrough; the explicit `LlmFallthroughSkill` aggregator is. Reword to match the post-S3.5 reality.
- [x] 8.4 Update the parent scratch issue `.scratch/routing-skill-claim-with-scoped-llm/01-routing-inversion-of-control.md`: change Status from `needs-triage` to `resolved`, add a closing note linking to S3.5 + this slice + the relevant memories (`feedback_picker_as_overlay_not_replacement`). Add the same closing note to the directory's tree if it has a README — otherwise leave the file in place as a historical record.
- [x] 8.5 If the `.scratch/asr-misroutes-quieter-as-weather/` and `.scratch/gemma-misroutes-pause-the-timer-as-cancel/` issues are now resolved by the scoped paths (matrix should show whether they are), update those scratch issues' Status accordingly. If still unresolved, leave them open and note "S3.6 scoped dispatch did not address this" in their bodies for future triage.

## 9. Spec + roadmap follow-up

- [x] 9.1 Apply the spec deltas (`specs/skill-routing/spec.md` ADDs and `specs/speech-understanding/spec.md` MODIFY) by running `openspec archive` when implementation is complete, all §7 UTM smokes pass, and §5.6 has recorded the matrix outcome. (Archiving now.)
- [x] 9.2 Filed `.scratch/bbc-scoped-prefers-station-over-album-name/README.md` (needs-triage) describing the "Play Six Music album" failure: scoped LLM picked `play_live_radio(station='Six Music')` instead of `play_audio(name='Six Music album')`. Documents plausible fixes (few-shot anchor, widen claim regex, corpus widening).
- [x] 9.3 Arm C did not ship cleanly — S3.6 entry in `design/ROADMAP.md` updated with the matrix table and the BBC regression's implications for S4: S4 should NOT assume scoped-from-day-one for content providers; matrix-gate per-skill, same as S3.6.

## 10. Rollback safety

- [x] 10.1 Document the rollback path in `eval-matrix.md`: flip `RADIOBOX_SKILL_PICKER=0` (existing env flag — no new flag introduced). The matrix harness writes a "Rollback path" section that captures this.
- [x] 10.2 Per-skill rollback: documented as a one-line revert of the `scoped_skills` list in `server.rs`. N/A for this ship (we shipped Arm C with the BBC override; no skill regressed post-deploy).
- [x] 10.3 Run `RADIOBOX_SKILL_PICKER=0 make test-local`. Result: same 4 pre-existing `mcp_contract` failures as with the picker on (recorded in commit `77d826d`). No new behavioural drift introduced by S3.6.
