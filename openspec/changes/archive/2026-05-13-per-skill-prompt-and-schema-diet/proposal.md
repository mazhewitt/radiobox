## Why

S2.5 gave each LLM-using skill ownership of its system-prompt fragment and tool subset, but the *content* of those fragments is still the pre-split union — every skill's fragment carries cross-skill rules ("the word 'timer' MUST appear", "bare 'stop' is playback_control") and every tool's `description` carries downstream-implementation prose the parser doesn't need. Two specific shapes hurt accuracy today: (a) the `playback_control` schema enum is `["pause","resume","stop"]` even though the runtime enum and the prompt both promise `louder / quieter / next / previous`, so the LLM has no schema-shaped slot for half the commands the prompt advertises; (b) the SHARED_FOOTER refuse-on-out-of-scope rule is linked to the silent prose-refusal bug ([memory: gemma4:e4b refuses audio with "I cannot help with that"]) where the model emits prose instead of a tool call. S3 is the slot the roadmap reserved to slim both surfaces — accuracy-eval-gated so any movement is measured against the 68-utterance corpus, not asserted.

## What Changes

- Trim each per-skill prompt fragment in [crates/radiobox-common/src/skill_prompts.rs](crates/radiobox-common/src/skill_prompts.rs) to only the rules that disambiguate that skill's own tools. Remove cross-skill rules from per-skill fragments (e.g. the timer fragment no longer carries 'stop everything' / 'shut up' examples; those move to `StopEverythingSkill`).
- Slim tool `description` fields to one-line action statements; drop downstream-implementation prose ("The orchestrator fetches the structured forecast and produces the spoken response — do not invent numbers.").
- **BREAKING (schema-shape)** Widen the `playback_control` schema enum to `["pause","resume","stop","volume_up","volume_down","next","previous"]` to match the runtime `PlaybackAction` enum's snake_case `serde` rename (verified at [crates/radiobox-voice/src/types.rs:72](crates/radiobox-voice/src/types.rs#L72)). The prompt fragment SHALL list trigger phrases — "louder" / "turn it up" → `volume_up`, "quieter" / "turn it down" → `volume_down`, "next" / "skip" → `next` — so the human vocabulary remains rich while the wire vocabulary stays exactly aligned with the deserialiser. The `ResolvedCommand::PlaybackControl(action)` runtime path already accepts all seven.
- Keep `heard_text` mandatory on every tool — reframe its purpose. By asking the model to echo the utterance as a field, we turn the tool call into a parse self-check: the gap between `heard_text` and the ASR transcript (or the `/say` input text) is a signal of how the model is interpreting the input, independent of which tool it picked. That accuracy signal is what makes the field load-bearing; the activations buffer's debug value is a free side benefit. No change to the spec requirement here.
- Reconsider the refuse-on-out-of-scope rule in `SHARED_FOOTER`. Either remove it (default to silent failure, which the wakeword satellite already suppresses) or rephrase it so the model emits a tool call with a sentinel rather than free-form prose.
- Keep the few-shot "PM" / "More or Less" / "Today" / "In Our Time" anchors in `BbcSkill` — they are load-bearing for short, ordinary-sounding programme titles.
- **Eval matrix gates the ship.** Run the 68-utterance corpus against four configurations: (P+S) new prompt + new schemas, (P-only) new prompt + current schemas, (S-only) current prompt + new schemas, (baseline) current prompt + current schemas. Pick the configuration that holds or improves pass rate over baseline. Record the matrix in the change directory.

**Not in scope.** Per-skill LLM calls (still one Gemma call per turn via `LlmFallthroughSkill`'s aggregator). The "pick a skill" LLM router (separate deferred slice). New skills. Mode infrastructure.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `speech-understanding`: the `playback_control` command schema gains four new actions (`volume_up`, `volume_down`, `next`, `previous`). The intent parser SHALL emit any of the seven actions when the corresponding utterance is recognised. The existing `Transcription traceability` requirement is unchanged — `heard_text` stays mandatory, with its purpose reframed as a parse-fidelity self-check.

## Impact

- **Phase.** Phase 2 (voice intent). Roadmap slice S3.
- **Deployment targets.** Mac Studio / UTM orchestrator only. No satellite or VM changes. No content-tier impact (still Tier 1/2/3 as today; this is parser-side).
- **Affected crates.**
  - `radiobox-common`: prompt fragments and tool schemas in `skill_prompts.rs` rewritten. Typed `*Args` structs gain new enum variants for `playback_control`.
  - `radiobox-voice`: no signature changes; the `PlaybackAction` runtime enum already covers the four new actions, so no parsing change beyond schema-enum widening.
  - `radiobox-orchestrator`: snapshot test from S2.5 (`assembled_prompt_matches_pre_s25_baseline`) is REPLACED — S3 deliberately drifts the assembled prompt and tool list from the pre-S2.5 baseline, so the regression gate moves to the eval-corpus pass rate.
- **Activations buffer.** No change. `heard_text` stays mandatory, so the `intent.heard_text` column remains NOT NULL.
- **Eval.** The 68-utterance corpus ([crates/radiobox-voice/tests/eval_corpus.rs](crates/radiobox-voice/tests/eval_corpus.rs)) is the primary regression gate. Baseline is the post-S2.5 number recorded in the S2.5 archive (61/68 = 89.7%). Ship gate: matrix winner ≥ baseline.
- **Risk.** `gemma4:e4b` is phrasing-sensitive; trimming the "play X is literal title" rule too aggressively could regress the BBC few-shot anchors. The eval matrix's P-only arm catches this before ship.
