## Why

S3.5 (`skill-claim-router-weather-spike`) shipped the architecture inversion as a one-skill spike: the trait widened (`claim` + `dispatch`), the `SkillPickerRouter` overlay landed, and `WeatherSkill` migrated to a scoped LLM call (`tools=[weather_query]` only). The eval matrix tied on accuracy and weather mean latency dropped 50% (8.1s → 4.0s) — enough to ship the spike but not enough to claim the pattern itself is a universal win.

The pattern is now additive, not a refactor (per the S3.5 retro). The next question is whether the other three LLM-using skills — `BbcSkill`, `TimerSkill`, `ShoppingListSkill` — also benefit. Each has different shape:

- **BBC** has the fattest tool surface in the aggregator (`play_live_radio`, `play_audio`, `search_bbc_sounds` plus rich per-tool descriptions and the "PM" / "More or Less" / "Today" / "In Our Time" few-shot anchors). It's the most likely scope-win on latency, but also the riskiest — `gemma4:e4b` is phrasing-sensitive on programme-title disambiguation, and the few-shots have been load-bearing through S3.
- **Timer** has six tools (`start/cancel/pause/resume/extend/query`) and the densest cross-skill rule set ("bare 'pause' is `playback_control`, not `pause_timer`"). Scoped dispatch removes that cross-skill rule from the prompt — clean for "the timer" utterances, dangerous if the picker mis-routes a bare-pause.
- **Shopping list** is the simplest: one tool (`add_to_shopping_list`), one prompt fragment, no cross-skill rules. Cleanest candidate to validate the multi-skill picker without entanglement.

The S3.5 picker advertises only `WeatherSkill` (and the fallthrough). Adding three more entries is the first real stress test of "pick a skill from a list" at scale — the first matrix attempt that advertised all 7 skills regressed non-weather 98.3% → 68.3% (see `feedback_picker_as_overlay_not_replacement`). This change re-attempts that move, carefully, with per-skill bisection if it loses.

This sits between S3.5 (done) and S4 (Spotify) in the roadmap. If it wins, S4 ships scoped from day one and the aggregator becomes the audio-only / picker-failure safety net for a shrinking set of LLM-using skills. If it loses on any subset, we ship a subset (whichever skills do win) and document where the pattern breaks.

## What Changes

- Add `claim` + `dispatch` + `description` impls to `BbcSkill`, `TimerSkill`, `ShoppingListSkill` mirroring `WeatherSkill`'s shape:
  - `BbcSkill::claim` keeps the existing live-station regex (so "play Radio 4" stays claim-routed, no LLM); `dispatch` issues a scoped LLM call with the BBC prompt fragment + `tools=[play_live_radio, play_audio, search_bbc_sounds]`.
  - `TimerSkill::claim` keeps the existing duration / cancel / extend / query regexes (so "set a 10 minute timer" stays claim-routed); `dispatch` issues a scoped LLM call for paraphrased utterances with the timer prompt fragment + `tools=[start_timer, cancel_timer, pause_timer, resume_timer, extend_timer, query_timer]`.
  - `ShoppingListSkill::claim` keeps the existing `ADD_TO_LIST_RE` regex ("add X to the shopping list") so the fast-path stays; `dispatch` issues a scoped LLM call with the shopping-list prompt fragment + `tools=[add_to_shopping_list]` only for the paraphrases the regex doesn't catch.
- Extend the picker prompt to include `bbc`, `timer`, `shopping_list` alongside `weather`. The fallthrough id stays in the option set.
- Preserve the **aggregator-safety-net invariant** from S3.5: BBC / timer / shopping prompt fragments + tool subsets remain registered in the aggregator. Audio-only utterances (ASR unavailable, `gemma_audio` fallback) and picker-failure paths continue to land in the aggregator. The picker is an overlay on the text-routable fast path, not a replacement.
- Codify the **picker-scope invariant** from S3.5 as a `skill-routing` spec scenario: the picker prompt MUST only advertise skills that have a real scoped `dispatch` (not the default fall-back to `try_dispatch`). This is the rule that prevented the 98.3% → 68.3% regression on the first matrix attempt; with this slice every advertised skill ships its own scoped path, so the invariant is preserved by construction.
- Eval-matrix decision gate with per-skill bisection:
  - **Arm A (baseline):** picker off — today's behaviour pre-S3.5.
  - **Arm B (S3.5 state):** picker on, advertising weather only — the just-shipped state.
  - **Arm C (this change):** picker on, advertising weather + bbc + timer + shopping_list.
  - **Bisection arms (run only if C regresses):** B + each new skill in isolation (B+bbc, B+timer, B+shopping) to identify which addition is to blame.
  - Ship Arm C iff all three subsets (overall / weather / non-weather) ≥ Arm B. Ship a subset if bisection finds one or two skills that regress and the rest do not. Revert everything new and keep Arm B if non-weather regresses across the board.
- Update `design/ROADMAP.md` with a new slice entry (S3.6) recording matrix outcome and which skills ended up advertised. Update `design/DESIGN.md`'s Skills section to reflect that scoped dispatch is now the shape for the four LLM-using skills (not just weather). Close the parent scratch issue `.scratch/routing-skill-claim-with-scoped-llm/01-routing-inversion-of-control.md`.

## Capabilities

### New Capabilities

(none — `skill-routing` already exists from S3.5)

### Modified Capabilities

- `skill-routing`: Today's spec covers the trait shape, picker prompt content, scoped-call invariants, and `route_path` observability. This change adds two MODIFIED scenarios:
  - **Picker-scope invariant** — the prompt MUST only advertise skills with their own scoped `dispatch` (not skills relying on the default fall-back). Promotes the S3.5 memory `feedback_picker_as_overlay_not_replacement` companion rule into the spec.
  - **Aggregator-safety-net invariant** — the aggregator's tool union MUST include every tool whose skill is advertised in the picker prompt. Codifies the S3.5 §3.3 reversal so a future migration can't re-introduce the audio-only-broken-on-UTM bug.
- `speech-understanding`: The S3.5 delta says "a skill that is selected via the skill-picker (or that claims directly) MAY make its own LLM call." This change extends that with: **scoped LLM calls SHALL omit cross-skill rules from their system prompt** — only the skill's own prompt fragment + the universal preamble (heard_text contract, wake-phrase rule). Codifies what S3.5's `WEATHER_SCOPED_SYSTEM_PROMPT` did by hand for three more skills.

## Impact

- **Code:**
  - `crates/radiobox-orchestrator/src/skills/bbc.rs` — add `claim` (keep existing live-station regex), `dispatch` (scoped LLM call), `description`, `BBC_SCOPED_SYSTEM_PROMPT`. Reuse `dispatch_live_station` / `dispatch_audio` / `dispatch_search` for the post-tool-call handlers.
  - `crates/radiobox-orchestrator/src/skills/timer.rs` — add `claim` (keep existing duration / cancel / extend / query regexes — see existing `try_dispatch` for the matchers), `dispatch` (scoped LLM call), `description`, `TIMER_SCOPED_SYSTEM_PROMPT`. Reuse `dispatch_timer`.
  - `crates/radiobox-orchestrator/src/skills/shopping_list.rs` — `claim` returns `None` (no regex), `dispatch` (scoped LLM call), `description`, `SHOPPING_LIST_SCOPED_SYSTEM_PROMPT`. Reuse `dispatch_shopping_list`.
  - `crates/radiobox-orchestrator/src/server.rs` — extend `scoped_skills` passed to `SkillPickerRouter::new` from `[WeatherSkill]` to `[WeatherSkill, BbcSkill, TimerSkill, ShoppingListSkill]`.
  - `crates/radiobox-orchestrator/src/skills/picker.rs` — the doc-comment on `new()` updates to describe the new advertised set; no logic change.
  - `crates/radiobox-orchestrator/tests/corpus_routing_matrix.rs` — extend the matrix to run arms A/B/C and the bisection sub-arms; write a more detailed `eval-matrix.md`.
  - Per-skill unit tests asserting each scoped tool list contains only its own tools (mirroring the `weather_scoped_tool_list_is_exactly_weather_query` test).
- **Config:** no new env flags. Behaviour controlled by the existing `RADIOBOX_SKILL_PICKER`. Picker advertised set is a code-level decision per skill (presence of a real `dispatch` impl).
- **APIs:** no external API changes. The activations buffer's `route_path` / `picker_pick` fields gain three new picker-pick values (`bbc`, `timer`, `shopping_list`); their wire format is `Skill::id()` so this is structural, not breaking.
- **Specs:** `skill-routing` (MODIFY — two new scenarios codifying the S3.5 invariants), `speech-understanding` (MODIFY — scoped prompts omit cross-skill rules).
- **Design docs:** `design/ROADMAP.md` (new S3.6 slice entry); `design/DESIGN.md` Skills section update (scoped dispatch is now multi-skill, not just weather). Parent scratch issue `.scratch/routing-skill-claim-with-scoped-llm/01-routing-inversion-of-control.md` closed (move to resolved-list under that directory's README or delete).
- **Deployment:** no change. Single Ollama model, single orchestrator binary. Same `gemma4:e4b` warm chat surface.
- **Phase:** Phase 3 (containers landed); internal orchestrator factoring on top of S3.5.
- **Risk:** picker mis-routing is the dominant risk — three new advertised ids mean the picker prompt is now four bullet items + fallthrough. The S3.5 retro showed gemma over-eagerly routes "Play X" to whichever skill has it in its description; the per-skill `description()` text needs to be sharp (and bisectable). Latency: a picker-routed path is two warm LLM calls (picker + scoped); the spike showed weather's scoped call is ~50% faster than the aggregator, but BBC's larger scoped tool list may not realise the same win. Matrix records mean latency per skill; we ship only configurations where wall-clock doesn't regress.
- **Sizing:** ~3 days. ~1 day implementation (the three skills mirror weather's shape; ~200 LoC per skill counting tests). ~1 day matrix run (8 arms = arms A/B/C plus up to 3 bisection sub-arms plus one re-run, ~5 min each on warm laptop Ollama, plus eval-matrix.md write-up). ~0.5 day UTM smoke + design doc updates + scratch close.
