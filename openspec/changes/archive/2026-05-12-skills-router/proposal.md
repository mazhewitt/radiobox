## Why

Roadmap slice S2 (see [design/ROADMAP.md](../../../design/ROADMAP.md)). Today the voice-intent layer is a monolith: `intent_regex.rs` (573 LOC) covers timer + playback + live-radio, and everything else falls into one big Gemma call configured with all 13 tools. The handler-side dispatch (`execute_*` functions) lives in [crates/radiobox-orchestrator/src/http.rs](../../../crates/radiobox-orchestrator/src/http.rs) — 3679 lines and growing — alongside HTTP routing, confirmation voice choreography, error mapping, and timer machinery. Every new intent (weather, maths, recipes) makes that file bigger and the prompt blurrier.

This slice reshapes the intent layer as a registry of `Skill` implementations, each owning its regex routes and (optionally) its prompt + tool subset + dispatch. Net behaviour is identical to today; the existing 50-utterance eval corpus is the validation gate. The win is structural: every downstream slice (S3 prompt diet, S4 Spotify, S5 weather, S6 maths) becomes additive — drop a new skill in the registry, leave every other skill untouched.

Two architectural deepening issues land alongside the refactor (filed under [.scratch/architecture-deepening/](../../../.scratch/architecture-deepening/)):

- **Issue 05** — `http.rs` is 3679 lines and pulls every orchestrator concern inward. S2's skill extraction directly closes this: intent dispatch, tool dispatch, and confirmation choreography move into per-skill modules behind the `Skill` trait. `http.rs` shrinks to HTTP wiring + skill-router invocation.
- **Issue 01** — confirmation voice path (canned vs TTS) is fragmented across three shallow modules with the decision tree buried in `http.rs`. S2 doesn't fully extract a `Confirmation` module, but it does establish a single seam: skills return a `SkillOutcome` carrying the confirmation text and (optional) canned-id hint, and the router calls one confirmation dispatcher. This consolidates the decision into one place even though full `Confirmation` extraction is deferred to its own slice.

## What Changes

- **NEW** `Skill` trait in `crates/radiobox-voice/src/skill.rs` (or a new `crates/radiobox-skills` crate if the dependency graph wants it). Surface:
  - `fn id(&self) -> &'static str` — the value written to `intent.skill` in the activations buffer.
  - `fn try_match(&self, utterance: &Utterance) -> Option<SkillMatch>` — regex (and optionally LLM) routing.
  - `async fn dispatch(&self, ctx: &SkillContext, match_: SkillMatch) -> SkillOutcome` — owns the side effects.
- **NEW** `Utterance { text, audio: Option<Bytes> }` and `SkillContext` (resolver client + state handles + tracing span) carried through dispatch.
- **NEW** `SkillRouter` in `crates/radiobox-orchestrator/src/skills/router.rs`. Walks a `Vec<Box<dyn Skill>>` in registration order; first match wins. Falls through to the configured fallthrough skill (`BbcSkill`) when no anchored regex hits.
- **MIGRATED** existing intent surface into skills (one module per skill under `crates/radiobox-orchestrator/src/skills/`):
  - `PlaybackControlSkill` — pure regex, extracted from `intent_regex.rs`.
  - `TimerSkill` — pure regex with duration grammar, extracted from `intent_regex.rs`. Subsumes the six `execute_*_timer` handlers in `http.rs`.
  - `StopEverythingSkill` — pure regex; subsumes `execute_stop_everything`.
  - `NowPlayingSkill` — pure regex; subsumes `execute_now_playing`-equivalent.
  - `ShoppingListSkill` — regex on `add X to the shopping list` plus LLM fallback; subsumes `execute_add_to_shopping_list`.
  - `BbcSkill` — regex for live stations + LLM fallback (the existing Gemma call) carrying `play_live_radio` / `play_audio` / `search_bbc_sounds`. **Configured as the router's fallthrough skill.** Subsumes `execute_voice_play`, `execute_voice_play_deferred`, `execute_voice_post_action`, `execute_resolved_command`.
- **MODIFIED** [crates/radiobox-orchestrator/src/http.rs](../../../crates/radiobox-orchestrator/src/http.rs) — `post_listen` and `post_say` reduce to: build `Utterance`, hand to `SkillRouter`, await `SkillOutcome`, run the confirmation dispatcher, write activation. Target shrink: ~2500 LOC removed from `http.rs` (every `execute_*` plus the dispatch/confirmation glue).
- **NEW** single confirmation dispatcher: one function that consumes `SkillOutcome.confirmation` (text + optional canned-id hint) and routes to canned-WAV-via-satellite or TTS. Lives in `crates/radiobox-orchestrator/src/confirmation.rs` as a thin extraction of today's `try_canned_short_circuit` + `speak_for_voice`. This is the seam that the future `Confirmation` deepening (issue 01) will deepen further.
- **MODIFIED** activations buffer: `intent.skill` is populated with the matching skill's `id()` (was `"monolithic"`); `intent.via` is set by the skill (`"regex"` for pure-regex skills, `"llm"` for skills that called the LLM, `"none"` for the no-match-no-fallthrough case).
- **REMOVED** `intent_regex.rs` — its regexes now live inside the relevant skill modules. The shared duration-grammar helpers move to `crates/radiobox-voice/src/grammar.rs` and stay reusable.
- **PRESERVED** the existing prompt and tool descriptions used by `BbcSkill`. S3 is the slice that slims them — keeping them identical here keeps the eval gate honest.

## Capabilities

### New Capabilities

None. Skills routing is an internal structural change; user-facing behaviour and HTTP contracts are unchanged.

### Modified Capabilities

- `activations-buffer`: the `intent.skill` field becomes a per-skill identifier (one of `playback-control`, `timer`, `stop-everything`, `now-playing`, `shopping-list`, `bbc`) instead of the literal `"monolithic"`. The `intent.via` field becomes truthful per skill rather than inferred from the request shape. Delta spec covers the new schema invariant and the back-compat note that activation records produced before S2 carry `intent.skill: "monolithic"`.

## Impact

- **Code**: ~2500 LOC moved out of [http.rs](../../../crates/radiobox-orchestrator/src/http.rs) into per-skill modules; ~300 LOC of new trait + router + confirmation dispatcher; ~150 LOC of test fixtures updated (the skill-router's contract becomes the new test surface, replacing direct calls into `execute_*` helpers). The `intent_regex` unit-test corpus moves into the skill that owns each regex.
- **Wire format**: none. HTTP endpoints, request/response shapes, tool schemas, and the activations JSON schema are unchanged except for the `intent.skill` / `intent.via` values inside it.
- **Configuration**: no new env vars. Skill registration order is in code (registration is the policy).
- **Dependencies**: no new crates. May introduce `crates/radiobox-skills` if the workspace dependency graph asks for it, but starting in `radiobox-voice` is the default.
- **Deployment**: no Quadlet changes, no Ansible changes. Standard `make deploy-utm` / `make deploy-pi` ships it.
- **Risk**: Medium. It is a code-move refactor that touches the hot voice path. The 50-utterance eval corpus from `crates/radiobox-voice/` is the validation gate — same pass rate as today is the bar. The interesting failure modes are (a) a regex that worked in `intent_regex.rs` gets reordered into a later skill and is shadowed by an earlier one (mitigated by first-match-wins discipline and anchored regexes), and (b) the confirmation dispatcher extraction subtly changes the canned-vs-TTS branch (mitigated by direct regression tests on `try_canned_short_circuit`'s observable behaviour).
- **Architectural debt closed**: `.scratch/architecture-deepening/05` (http.rs elephant) is the headline win. `.scratch/architecture-deepening/01` (confirmation voice) is partially addressed — the decision tree consolidates at one seam, but the three sink-wrapper modules (`canned_lookup`, `satellite_client`, `tts`) remain separate until a follow-up slice.
- **Out of scope**: Per-skill prompt diet (S3). New skills (S4–S6). Mode infrastructure (S7). Full `Confirmation` module extraction. Changes to resolver, satellite, or voice (ASR / wakeword) code paths.

## Phase

Phase 3 (on-host containers). Pure orchestrator refactor; no deployment-surface changes.
