## 1. Confirmation dispatcher extraction (mac-studio)

Lift today's canned-vs-TTS decision into one module before any skill moves, so a regression bisects cleanly.

- [x] 1.1 Create `crates/radiobox-orchestrator/src/confirmation.rs` exposing `dispatch_confirmation(state, text) -> Option<TtsDiagnostic>`. Bodies of `try_canned_short_circuit` and `speak_for_voice` moved in. (Signature deviates from the planned `hint: Option<Confirmation>` form — `Confirmation` lands in §2.1; this commit preserves the text-based call shape so http.rs callers change one line each. The hint form is wired up in §3 when the BBC skill produces it.)
- [x] 1.2 `confirmation::tests` carries the three observable branches: canned-id match dispatches satellite POST, satellite-404 falls through to Piper, non-canned text calls Piper directly.
- [x] 1.3 http.rs callers renamed `speak_confirm` → `confirmation::dispatch_confirmation`; `speak_error` re-exported from the new module. Decision tree unchanged.
- [ ] 1.4 Run the 50-utterance eval corpus (`cargo test -p radiobox-voice eval -- --nocapture`) and confirm pass-rate unchanged. (Eval tests are `#[ignored]` and require live Ollama + recorded user audio — defer to S7 validation gate. Unit-test surface in `confirmation::tests` is green.)

Committed as `cb94b05 Extract confirmation dispatcher (S2 prep)`.

## 2. Skill trait and router scaffold (mac-studio)

- [x] 2.1 `Skill` trait, `Utterance`, `SkillMatch`, `SkillContext`, `SkillOutcome`, `Confirmation`, `IntentVia`, plus `FallthroughMatch` and `SkillDispatchFuture` defined in `crates/radiobox-voice/src/skill.rs` and re-exported. `Skill<Ctx>` is generic over context so the trait can sit in `radiobox-voice` without pulling in `ServerState`; `SkillContext` is a marker trait the concrete `OrchestratorContext` (orchestrator crate) implements. Dispatch returns `Pin<Box<dyn Future>>` for dyn-safety — no `async-trait` dep.
- [x] 2.2 `crates/radiobox-orchestrator/src/skills/mod.rs` declares the skills module and exports `SkillRouter` + `OrchestratorContext`.
- [x] 2.3 `SkillRouter::new(skills, fallthrough)` and `SkillRouter::route(ctx, utt) -> SkillOutcome` walk skills in registration order; first regex match wins; no match → `fallthrough.dispatch(ctx, SkillMatch::fallthrough(utt))`.
- [x] 2.4 `skills/router_tests.rs` covers the three invariants: (a) earlier skill shadows later, (b) no-match falls through, (c) dispatch receives the matched skill's own `SkillMatch`, not a `FallthroughMatch`.

Committed as `5a658c4 Add Skill trait + SkillRouter scaffold (S2 part 2)`.

## 3. Migrate BBC skill (mac-studio)

Landed as a **shadow implementation**: `BbcSkill` exists and is tested in isolation through `SkillRouter`, but `post_listen` / `post_say` still use the existing helpers. The post_listen rewire (§3.4) folds into §4.7 so the `AppError → SkillOutcome` adapter is designed once during the full router takeover rather than twice.

- [x] 3.1 `crates/radiobox-orchestrator/src/skills/bbc.rs` exists. `BbcSkill::try_match` matches live-station phrases via `intent_regex::match_command` (filtered to `Command::PlayLiveRadio`) and resolves to a `ResolvedCommand`. `dispatch` runs the LLM for `FallthroughMatch` and delegates to `http::execute_voice_resolved_command` for both regex- and LLM-derived `ResolvedCommand`s. The execute helpers (`execute_voice_play`, `execute_voice_play_deferred`, `execute_voice_post_action`, `execute_resolved_command`, `execute_voice_resolved_command`) are now `pub(crate)`.
- [~] 3.2 `SkillOutcome.confirmation` carries the play-confirmation text + canned-id hint from `play_confirmation_text` + `canned_lookup::canned_id_for`. *Caveat*: while `post_listen` still uses the legacy path, `execute_voice_resolved_command` keeps dispatching the confirmation internally — so emitting `confirmation` from the router would speak twice. The hint is informational until §4.7 lands and the router becomes the only dispatch surface.
- [~] 3.3 `BbcSkill::new()` is constructed and exercised in tests; it is *not* yet registered in a shared `SkillRouter` held by `ServerState`. The router instance + fallthrough wiring lands with §4.7.
- [→ §4.7] 3.4 `post_listen` / `post_say` rewire deferred to §4.7.
- [→ §7.2] 3.5 Eval corpus re-run deferred to §7.2 (no production path change in this commit, so the corpus is by-construction unchanged).

## 4. Migrate closed-vocab skills (mac-studio)

Landed as shadow implementations (S2 §4 part a). Each skill exists, is tested in isolation through the router, and delegates to `http::execute_voice_resolved_command` via the shared `dispatch_via_legacy` helper. The post_listen / post_say rewire (§4.7) is broken out as a follow-up because it requires extending `SkillOutcome` with an error-shape adapter to map `AppError → SkillOutcome → Response`, and that's a design decision worth its own commit (and its own conversation about whether to add a `SkillResult { Success(Value), Failure(SkillFailure) }` field, vs. wedging error envelopes into `result`).

- [x] 4.1 `crates/radiobox-orchestrator/src/skills/timer.rs` — `TimerSkill::try_match` filters `intent_regex::match_command` for timer variants; `dispatch` delegates via `shared::dispatch_via_legacy`. 6 unit tests.
- [x] 4.2 `crates/radiobox-orchestrator/src/skills/playback_control.rs` — `PlaybackControlSkill` (id `"playback-control"`), regex via `intent_regex` filter. 4 unit tests covering pause/resume/stop, next/louder/quieter, and rejection.
- [x] 4.3 `crates/radiobox-orchestrator/src/skills/stop_everything.rs` — `StopEverythingSkill` (id `"stop-everything"`). 4 tests covering "stop everything" match and "stop" / "stop the timer" rejection. Registration order to be enforced in §4.7 (must be before Timer + Bbc).
- [x] 4.4 `crates/radiobox-orchestrator/src/skills/now_playing.rs` — `NowPlayingSkill` (id `"now-playing"`) owns a new regex covering "what's playing", "what's on", "what am I listening to", "now playing". The current voice path had no closed-vocab now-playing match — this is net-new and is the first slice's-worth of latency win for that intent. 3 unit tests.
- [x] 4.5 `crates/radiobox-orchestrator/src/skills/shopping_list.rs` — `ShoppingListSkill` (id `"shopping-list"`) owns a new `add X to the [my] shopping list` regex. 5 unit tests. *Caveat*: the LLM-fallback branch (when the regex misses and the LLM produces `AddToShoppingList`) is still handled via `BbcSkill`'s fallthrough path delegating to `execute_add_to_shopping_list`. Per-skill LLM fallback is a follow-up.
- [x] 4.6 New per-skill tests live alongside each skill module; no relocations from `intent_regex.rs` / `http.rs::tests` yet — those move with §5.1 / §5.2 when the legacy helpers are deleted.
- [ ] 4.7 **DEFERRED** — `post_listen` / `post_say` rewire through `SkillRouter`. Requires SkillOutcome error-adapter design (see header note). Closed-vocab branch in `http.rs` stays in place until this lands.
- [ ] 4.8 Eval corpus re-run — also deferred to §7.2.

## 5. Remove the monolith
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
