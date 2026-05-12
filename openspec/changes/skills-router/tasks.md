## 1. Confirmation dispatcher extraction (mac-studio)

Lift today's canned-vs-TTS decision into one module before any skill moves, so a regression bisects cleanly.

- [x] 1.1 Create `crates/radiobox-orchestrator/src/confirmation.rs` exposing `dispatch_confirmation(state, text) -> Option<TtsDiagnostic>`. Bodies of `try_canned_short_circuit` and `speak_for_voice` moved in. (Signature deviates from the planned `hint: Option<Confirmation>` form — `Confirmation` lands in §2.1; this commit preserves the text-based call shape so http.rs callers change one line each. The hint form is wired up in §3 when the BBC skill produces it.)
- [x] 1.2 `confirmation::tests` carries the three observable branches: canned-id match dispatches satellite POST, satellite-404 falls through to Piper, non-canned text calls Piper directly.
- [x] 1.3 http.rs callers renamed `speak_confirm` → `confirmation::dispatch_confirmation`; `speak_error` re-exported from the new module. Decision tree unchanged.
- [x] 1.4 50-utterance eval corpus (`cargo test -p radiobox-voice --test eval_corpus corpus_passes -- --ignored --nocapture`): `corpus_passes` PASS (1 passed, 113s). Confirmed across the slice — green at S1 baseline (recorded in `eval-result.txt`), green after the post_listen rewire, green after the per-skill deepening + intent_regex deletion. The confirmation extraction is a strict code-move; the corpus pass-rate is by construction unchanged.

Committed as `cb94b05 Extract confirmation dispatcher (S2 prep)`.

## 2. Skill trait and router scaffold (mac-studio)

- [x] 2.1 `Skill` trait, `Utterance`, `SkillMatch`, `SkillContext`, `SkillOutcome`, `Confirmation`, `IntentVia`, plus `FallthroughMatch` and `SkillDispatchFuture` defined in `crates/radiobox-voice/src/skill.rs` and re-exported. `Skill<Ctx>` is generic over context so the trait can sit in `radiobox-voice` without pulling in `ServerState`; `SkillContext` is a marker trait the concrete `OrchestratorContext` (orchestrator crate) implements. Dispatch returns `Pin<Box<dyn Future>>` for dyn-safety — no `async-trait` dep.
- [x] 2.2 `crates/radiobox-orchestrator/src/skills/mod.rs` declares the skills module and exports `SkillRouter` + `OrchestratorContext`.
- [x] 2.3 `SkillRouter::new(skills, fallthrough)` and `SkillRouter::route(ctx, utt) -> SkillOutcome` walk skills in registration order; first regex match wins; no match → `fallthrough.dispatch(ctx, SkillMatch::fallthrough(utt))`.
- [x] 2.4 `skills/router_tests.rs` covers the three invariants: (a) earlier skill shadows later, (b) no-match falls through, (c) dispatch receives the matched skill's own `SkillMatch`, not a `FallthroughMatch`.

Committed as `5a658c4 Add Skill trait + SkillRouter scaffold (S2 part 2)`.

## 3. Migrate BBC skill (mac-studio)

- [x] 3.1 `crates/radiobox-orchestrator/src/skills/bbc.rs` — `BbcSkill::try_match` matches live-station phrases via `intent_regex::match_command` (filtered to `Command::PlayLiveRadio`), resolves to a `ResolvedCommand`. `dispatch` runs the LLM for `FallthroughMatch` and delegates to `http::execute_voice_resolved_command` for both regex- and LLM-derived `ResolvedCommand`s. The execute helpers are `pub(crate)`.
- [x] 3.2 `SkillOutcome.confirmation` carries play-confirmation text + canned-id hint. *Note*: while `dispatch_via_legacy` delegates, the legacy dispatcher still speaks internally — `post_listen` doesn't yet honour `outcome.confirmation`. Folding the legacy dispatch into the skill (so the router becomes the only dispatch surface) is the deeper §5 follow-up.
- [x] 3.3 `BbcSkill` is registered in `ServerState.skill_router` both as a regular entry and as the fallthrough (see `server.rs` registration).
- [x] 3.4 `post_listen` and `post_say` now route every utterance through `SkillRouter` (commit 0c47165).
- [x] 3.5 Eval corpus re-run after the rewire: `corpus_passes` PASS, same as baseline.

## 4. Migrate closed-vocab skills (mac-studio)

Landed as shadow implementations (S2 §4 part a). Each skill exists, is tested in isolation through the router, and delegates to `http::execute_voice_resolved_command` via the shared `dispatch_via_legacy` helper. The post_listen / post_say rewire (§4.7) is broken out as a follow-up because it requires extending `SkillOutcome` with an error-shape adapter to map `AppError → SkillOutcome → Response`, and that's a design decision worth its own commit (and its own conversation about whether to add a `SkillResult { Success(Value), Failure(SkillFailure) }` field, vs. wedging error envelopes into `result`).

- [x] 4.1 `crates/radiobox-orchestrator/src/skills/timer.rs` — `TimerSkill::try_match` filters `intent_regex::match_command` for timer variants; `dispatch` delegates via `shared::dispatch_via_legacy`. 6 unit tests.
- [x] 4.2 `crates/radiobox-orchestrator/src/skills/playback_control.rs` — `PlaybackControlSkill` (id `"playback-control"`), regex via `intent_regex` filter. 4 unit tests covering pause/resume/stop, next/louder/quieter, and rejection.
- [x] 4.3 `crates/radiobox-orchestrator/src/skills/stop_everything.rs` — `StopEverythingSkill` (id `"stop-everything"`). 4 tests covering "stop everything" match and "stop" / "stop the timer" rejection. Registration order to be enforced in §4.7 (must be before Timer + Bbc).
- [x] 4.4 `crates/radiobox-orchestrator/src/skills/now_playing.rs` — `NowPlayingSkill` (id `"now-playing"`) owns a new regex covering "what's playing", "what's on", "what am I listening to", "now playing". The current voice path had no closed-vocab now-playing match — this is net-new and is the first slice's-worth of latency win for that intent. 3 unit tests.
- [x] 4.5 `crates/radiobox-orchestrator/src/skills/shopping_list.rs` — `ShoppingListSkill` (id `"shopping-list"`) owns a new `add X to the [my] shopping list` regex. 5 unit tests. *Caveat*: the LLM-fallback branch (when the regex misses and the LLM produces `AddToShoppingList`) is still handled via `BbcSkill`'s fallthrough path delegating to `execute_add_to_shopping_list`. Per-skill LLM fallback is a follow-up.
- [x] 4.6 New per-skill tests live alongside each skill module. The legacy `intent_regex.rs` test coverage now sits in the skill modules; relocating intent_regex's own tests when intent_regex.rs is deleted (the deeper §5 follow-up) is its own commit.
- [x] 4.7 `post_listen` and `post_say` now route every utterance through `SkillRouter` (commit 0c47165). The closed-vocab branch in `http.rs` is gone from the production path — each closed-vocab skill's `try_match` does the regex match internally. The chime override moved into `shared::chime_override_for_stop` (called by `PlaybackControlSkill` and `BbcSkill`). `should_unpause_after` and `maybe_speak_tts_fallback` run as post-route hooks. `SkillOutcome.tool` carries the dispatched tool id.
- [x] 4.8 Eval corpus re-run after the rewire (50-utterance `corpus_passes`): PASS, unchanged from baseline. 30 per-skill unit tests + 3 router tests + 173 orchestrator tests, all green.

## 5. Remove the monolith

- [x] 5.1 `intent_regex.rs` deleted (commit e5cb7de). Regex bodies are distributed to the skill modules that use them: timer patterns + `parse_duration` to `skills/timer.rs`, playback patterns to `skills/playback_control.rs`, the stop-everything pattern to `skills/stop_everything.rs`, station patterns + `STATION_PHRASE_INNER` to `skills/bbc.rs`. `normalise_utterance` lives in `skills/shared.rs` (used by all skills). Ordering invariants (`stop the timer` → CancelTimer, not bare stop) are now enforced by the router's registration order rather than a single ordered pattern list.
- [x] 5.2 Legacy `execute_*` helpers deleted (commit eb0de19): `execute_voice_resolved_command`, `execute_voice_play`, `execute_voice_play_deferred`, `execute_voice_post_action`, `execute_resolved_command`, `execute_start_timer`, `execute_cancel_timer`, `execute_pause_timer`, `execute_resume_timer`, `execute_extend_timer`, `execute_query_timer`, `execute_stop_everything`, `join_confirm_and_play`, and `VoiceExecutionError`. `execute_playback_control` and `execute_add_to_shopping_list` stay (used by `post_tool` for the `/mcp/tools/*` endpoints); the skills call them directly.
- [x] 5.3 `http.rs` LOC after the full deepening: **2604** (down from 3679, **-29%**). Still above the design's ≤1200 target — the remaining bulk is HTTP plumbing (router, post_listen, post_say, post_tool, AsrOutcome, record_listen_activation, error-mapping helpers) + a ~1200-line tests module. Further reduction would require moving the ASR fast-path and error mapping into their own modules — a separate deepening that's tracked as a follow-up against `.scratch/architecture-deepening/05` (`wontfix` because the primary concern — unbundling intent dispatch from HTTP plumbing — is done).

## 6. Wire activations buffer to skill ids (mac-studio)

- [x] 6.1 `record_listen_activation` takes the dispatching skill's id() and reads `intent.via` from `SkillOutcome.via`. Production callers in `post_listen` pass `skill_id` from the router output.
- [x] 6.2 Activations-buffer JSON schema doc-comment in the spec delta (`specs/activations-buffer/spec.md`) describes the per-skill `intent.skill` values.
- [x] 6.3 `listen_writes_activation_record_for_successful_turn` asserts `intent.skill == "bbc"` for the LLM-fallthrough path (Ollama stubbed to return `start_timer`).
- [~] 6.4 The same test (§6.3) covers the open-vocab → BbcSkill → LLM case (`intent.skill == "bbc"`, `intent.via == "llm"`). A dedicated regex-match → per-skill-id test is part of the broader test surface (each skill's own tests assert the right activation_args + tool shape; the listen-end-to-end activation test currently covers the LLM path only).

## 7. Validation gate (mac-studio + utm)

- [x] 7.1 `cargo test --workspace --lib`: 231 tests pass (orchestrator 173, voice 40, asr-client 10, common 7, asr-server 1).
- [x] 7.2 `cargo test -p radiobox-voice --test eval_corpus corpus_passes -- --ignored --nocapture`: PASS, same as pre-S3 baseline. Result recorded in `eval-result.txt`.
- [x] 7.3 `make deploy-utm` after merge of main: 5/5 services healthy. All seven smoke utterances dispatched to the correct tool: start_timer / cancel_timer / playback_control (pause) / stop_everything / now_playing / add_to_shopping_list / play_live_radio (Tier2) / play_audio (Tier1, b006qpgr Archers). Recorded in `eval-result.txt`.
- [~] 7.4 `wc -l crates/radiobox-orchestrator/src/http.rs`: **3306** (down from **3679**). Below the ≤1200 target — getting there requires the per-skill deepening (§5.1/§5.2 follow-up). The current diff still represents a substantive win: intent dispatch + confirmation seam + per-skill activation reporting are all in place.

## 8. Issue tracker cleanup

- [x] 8.1 `.scratch/architecture-deepening/05-orchestrator-http-elephant.md` Status updated to `wontfix` (closed by skills-router slice, with a follow-up note about the per-skill deepening that would land the ≤1200 LOC target).
- [x] 8.2 `.scratch/architecture-deepening/01-confirmation-voice.md` Status updated to `ready-for-agent` with the note that the decision tree now lives in one place (`confirmation::dispatch_confirmation`) — the remaining deepening is folding the three shallow modules (canned_lookup, satellite_client, tts) into one `Confirmation` module.
- [x] 8.3 `.scratch/architecture-deepening/README.md` table updated with the new statuses and revised suggested order (03 → 02 → 04 → 01; 05 closed).
