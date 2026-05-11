## 1. Confirmation dispatcher extraction (mac-studio)

Lift today's canned-vs-TTS decision into one module before any skill moves, so a regression bisects cleanly.

- [ ] 1.1 Create `crates/radiobox-orchestrator/src/confirmation.rs` exposing `dispatch_confirmation(state: &Arc<ServerState>, hint: Option<Confirmation>) -> ConfirmationDiagnostic`. Move the bodies of `try_canned_short_circuit` and `speak_for_voice` from `http.rs` into this module.
- [ ] 1.2 Move the `try_canned_short_circuit` test module (currently in `http.rs` if present, or `canned_lookup`) next to the new function and assert on its observable branches: canned-id found → satellite POST taken; no canned-id → TTS taken; both fail → error diagnostic.
- [ ] 1.3 Update `http.rs` to call `dispatch_confirmation` at every site that today calls `try_canned_short_circuit` or `speak_for_voice` directly. The decision tree must not change shape yet — same canned-id lookup, same satellite-POST first, same TTS fallback.
- [ ] 1.4 Run the existing 50-utterance eval corpus (`cargo test -p radiobox-voice eval -- --nocapture`) and confirm pass-rate is unchanged. Commit as `Extract confirmation dispatcher (S2 prep)`.

## 2. Skill trait and router scaffold (mac-studio)

- [ ] 2.1 Define `Skill` trait, `Utterance`, `SkillMatch`, `SkillContext`, `SkillOutcome`, `Confirmation`, and `IntentVia` in `crates/radiobox-voice/src/skill.rs`. Re-export from the crate root.
- [ ] 2.2 Create `crates/radiobox-orchestrator/src/skills/mod.rs` declaring the per-skill submodules and exporting `SkillRouter`.
- [ ] 2.3 Implement `SkillRouter::new(skills: Vec<Box<dyn Skill>>, fallthrough: Box<dyn Skill>)` and `SkillRouter::route(&self, ctx, utt) -> SkillOutcome` — walk in registration order, first match wins, fall through if no `try_match` returns `Some`.
- [ ] 2.4 Add `crates/radiobox-orchestrator/src/skills/router_tests.rs` covering: (a) earlier skill shadows later; (b) no-match falls through; (c) `dispatch` is called with the matched skill's `SkillMatch`, not the fallthrough's.

## 3. Migrate BBC skill (mac-studio)

This is the largest chunk — `BbcSkill` absorbs every `execute_voice_*` and `execute_resolved_command` path. Land it before the closed-vocab skills so the LLM path is exercised by the eval corpus on every subsequent commit.

- [ ] 3.1 Create `crates/radiobox-orchestrator/src/skills/bbc.rs`. `BbcSkill::try_match` does the live-station regex from `intent_regex.rs`; `dispatch` owns the LLM call + tool dispatch + post-action choreography that today lives across `execute_voice_play`, `execute_voice_play_deferred`, `execute_voice_post_action`, and `execute_resolved_command`.
- [ ] 3.2 `BbcSkill::dispatch` returns a `SkillOutcome` whose `confirmation` carries the play-confirmation text from `play_confirmation_text` and the canned-id hint from `canned_lookup::canned_id_for`. Stop calling `dispatch_confirmation` from inside `dispatch` — the router does it.
- [ ] 3.3 Wire `BbcSkill` as both a regular registry entry (so its regex wins fast) and as the router's fallthrough skill.
- [ ] 3.4 Update `post_listen` and `post_say` in `http.rs` to route through `SkillRouter` for utterances the BBC skill would have handled. The closed-vocab paths still run their existing `execute_*` helpers in this commit — that migration is step 4.
- [ ] 3.5 Re-run the eval corpus. Pass-rate must be unchanged. Commit as `Migrate BBC intent into skills router`.

## 4. Migrate closed-vocab skills (mac-studio)

- [ ] 4.1 Create `crates/radiobox-orchestrator/src/skills/timer.rs`. `TimerSkill::try_match` carries the duration grammar from `intent_regex.rs`; `dispatch` subsumes `execute_start_timer`, `execute_cancel_timer`, `execute_pause_timer`, `execute_resume_timer`, `execute_extend_timer`, and `execute_query_timer`.
- [ ] 4.2 Create `crates/radiobox-orchestrator/src/skills/playback_control.rs`. Subsumes `execute_playback_control`.
- [ ] 4.3 Create `crates/radiobox-orchestrator/src/skills/stop_everything.rs`. Subsumes `execute_stop_everything`. Register **before** `TimerSkill` and `BbcSkill` so "stop" never shadows.
- [ ] 4.4 Create `crates/radiobox-orchestrator/src/skills/now_playing.rs`. Owns the now-playing regex and reads from `ServerState`'s `NowPlayingState` via `SkillContext`.
- [ ] 4.5 Create `crates/radiobox-orchestrator/src/skills/shopping_list.rs`. `try_match` handles the `add X to the shopping list` regex; `dispatch` either resolves the item directly or invokes the LLM fallback before calling the resolver. Subsumes `execute_add_to_shopping_list`.
- [ ] 4.6 Move each skill's existing unit-test cases from `intent_regex.rs` and from `http.rs::tests` into the new per-skill module.
- [ ] 4.7 Update `post_listen` and `post_say` to route every utterance through `SkillRouter`. Remove the closed-vocab branch from `http.rs` entirely.
- [ ] 4.8 Run the eval corpus and the new per-skill unit tests; pass-rate unchanged. Commit as `Migrate closed-vocab intents into skills router`.

## 5. Remove the monolith (mac-studio)

- [ ] 5.1 Delete `crates/radiobox-orchestrator/src/intent_regex.rs`. Move any shared duration-grammar helpers to `crates/radiobox-voice/src/grammar.rs`.
- [ ] 5.2 Delete the `execute_*` functions in `http.rs` whose bodies are now empty wrappers. Delete `execute_voice_resolved_command`, `execute_voice_play`, `execute_voice_play_deferred`, `execute_voice_post_action`, `execute_resolved_command`, `execute_playback_control`, `execute_start_timer`, `execute_cancel_timer`, `execute_pause_timer`, `execute_resume_timer`, `execute_extend_timer`, `execute_query_timer`, `execute_stop_everything`, `execute_add_to_shopping_list` once their final callers are gone.
- [ ] 5.3 Confirm `http.rs` LOC is ≤ 1200. If higher, file a follow-up ticket against `.scratch/architecture-deepening/05` rather than expanding S2's scope.

## 6. Wire activations buffer to skill ids (mac-studio)

- [ ] 6.1 Update the `ActivationEvent` construction in `post_listen` to read `intent.skill` from `SkillOutcome.skill_id` (the dispatching skill's `id()`) and `intent.via` from `SkillOutcome.via`.
- [ ] 6.2 Update the activations-buffer JSON schema doc-comment in `activations.rs` to match the modified `intent.skill` values in the spec delta.
- [ ] 6.3 Add a unit test that drives the router with a regex-match utterance and asserts the recorded `intent.skill` equals the matching skill's `id()`, not `"monolithic"`.
- [ ] 6.4 Add a unit test that drives the router with an open-vocab utterance falling through to `BbcSkill`'s LLM path and asserts `intent.skill == "bbc"` and `intent.via == "llm"`.

## 7. Validation gate (mac-studio + utm)

- [ ] 7.1 Run `cargo test --workspace` from the laptop. All tests pass.
- [ ] 7.2 Run `cargo test -p radiobox-voice eval -- --nocapture` and confirm the 50-utterance corpus pass-rate is at least the pre-S2 baseline. Record the result in the change directory as `eval-result.txt`.
- [ ] 7.3 `make deploy-utm`; run a smoke pass covering one utterance per skill (timer, playback, stop, now-playing, shopping, bbc-live, bbc-vod) and confirm each lands on the correct `intent.skill` in the activations record.
- [ ] 7.4 Confirm `http.rs` LOC ≤ 1200 (`wc -l crates/radiobox-orchestrator/src/http.rs`) and record the before/after numbers in `eval-result.txt`.

## 8. Issue tracker cleanup

- [ ] 8.1 Update `.scratch/architecture-deepening/05-orchestrator-http-elephant.md` Status to `wontfix` with a note: "closed by skills-router slice". Move the file to `.scratch/archive/` or delete per the issue-tracker convention.
- [ ] 8.2 Update `.scratch/architecture-deepening/01-confirmation-voice.md` Status to `ready-for-agent` and amend the description: the canned-vs-TTS decision now lives in one place (`confirmation.rs::dispatch_confirmation`); the remaining deepening work is folding `canned_lookup` + `satellite_client` + `tts` into a single `Confirmation` module.
- [ ] 8.3 Update `.scratch/architecture-deepening/README.md` table to reflect the new statuses.
