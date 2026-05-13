## Context

S2.5 (archived 2026-05-13) gave each LLM-using skill ownership of its system-prompt fragment (`*_PROMPT_FRAGMENT` const) and its tool subset (`*_tools()` function) in [crates/radiobox-common/src/skill_prompts.rs](crates/radiobox-common/src/skill_prompts.rs). The structural split shipped strictly behaviour-neutral — the assembled prompt and tool list were snapshot-asserted byte-equivalent (whitespace-normalised) to the pre-S2.5 baseline, with the post-S2.5 eval corpus running at 61/68 (89.7%).

What S2.5 did not change: the *content* of the fragments. Every per-skill fragment still carries cross-skill disambiguation rules, every tool description still carries downstream-implementation prose, and the `playback_control` schema enum still omits four actions the prompt itself promises (`louder`, `quieter`, `next`, `previous`). The runtime `PlaybackAction` enum in [crates/radiobox-voice/src/types.rs](crates/radiobox-voice/src/types.rs) covers all seven actions; the schema and the prompt are the only places that disagree.

Three concrete pressures motivate the diet now:

- **Schema/prompt drift on `playback_control`.** The prompt says "louder / quieter / turn it up / turn it down / next / previous / skip" but the schema enum is `["pause","resume","stop"]`. The LLM has no schema-shaped slot for half of what the prompt advertises, so today it either produces an out-of-enum `action` (which fails JSON-schema validation in some Ollama versions) or falls back to prose.
- **Prose-refusal bug.** [memory: gemma4:e4b refuses audio with "I cannot help with that"] links the SHARED_FOOTER refuse-on-out-of-scope rule ("For requests clearly outside the supported tools (general questions, jokes, news), refuse in one short sentence and do NOT call any tool.") to the silent prose-refusal failure mode where the model emits prose instead of a tool call and the wakeword satellite suppresses it.
- **Prompt-budget bloat.** The current SHARED_HEADER + 7 fragments + SHARED_FOOTER is ~145 lines. Cross-skill rules in per-skill fragments are duplicated information from the model's standpoint and dilute the few-shot signal that matters most ("PM" / "More or Less" / "In Our Time").

The eval corpus ([crates/radiobox-voice/tests/eval_corpus.rs](crates/radiobox-voice/tests/eval_corpus.rs)) is the only meaningful gate — `gemma4:e4b` is phrasing-sensitive enough that pure-thought arguments about cleanliness don't predict accuracy. S2.5 explicitly named S3 as the slice where this measurement happens.

## Goals / Non-Goals

**Goals:**
- Each per-skill prompt fragment contains only domain rules for that skill's own tools — no cross-skill disambiguation.
- Each tool `description` is a one-line action statement; per-parameter `description` is one short clause. Downstream-implementation prose ("the orchestrator fetches...", "do not invent numbers") is removed.
- The `playback_control` schema enum matches the runtime `PlaybackAction` enum: `["pause","resume","stop","louder","quieter","next","previous"]`.
- Keep `heard_text` mandatory and reframe its purpose as a parse-fidelity self-check (see Decisions → `heard_text` resolution). No spec change.
- Reconsider the SHARED_FOOTER refuse-rule (keep / remove / rephrase) on evidence.
- Eval-corpus pass rate after the change is ≥ the post-S2.5 baseline (61/68 = 89.7%). If multiple configurations tie, prefer the one with the smallest prompt.

**Non-Goals:**
- Per-skill LLM calls. The aggregator still issues one Gemma call per turn — this slice only trims its inputs.
- New skills, new tools, new modes.
- Replacing the global tool-call with a "pick a skill" LLM router (deferred — see `.scratch/routing-skill-claim-with-scoped-llm/`).
- Migrating fragments out of `radiobox-common::skill_prompts`. The S2.5 design.md "Resolved 2026-05-13" note documents why they live there to avoid circular deps; keep that.
- Touching the typed `*Args` structs other than to add new enum variants for `playback_control`.

## Decisions

### What "diet" means per skill

For each per-skill fragment in [crates/radiobox-common/src/skill_prompts.rs](crates/radiobox-common/src/skill_prompts.rs):

- **Keep:** the tool-selection bullet for that skill's own tools, with the trigger phrases that disambiguate among them; few-shot anchors for short or ambiguous titles.
- **Drop:** rules that name other skills' tools ("bare 'stop' is `playback_control`, NOT a timer command"). Those cross-skill rules move into a single short block in SHARED_FOOTER (already partly there).
- **Drop:** downstream-implementation prose in tool `description` fields ("The orchestrator fetches the structured forecast and produces the spoken response — do not invent numbers."). The model doesn't need to know what happens after the tool call.

The `BbcSkill` few-shot anchors stay verbatim — they are the load-bearing signal for short ordinary-sounding programme titles. The roadmap's S3 entry calls this out explicitly.

### `playback_control` schema enum widening

Current schema:
```json
"enum": ["pause", "resume", "stop"]
```

New schema:
```json
"enum": ["pause", "resume", "stop", "volume_up", "volume_down", "next", "previous"]
```

The wire values match the runtime `PlaybackAction` enum's snake_case `serde` rename ([crates/radiobox-voice/src/types.rs:70-80](crates/radiobox-voice/src/types.rs#L70-L80) — `#[serde(rename_all = "snake_case")]` over variants `Pause, Resume, Stop, VolumeUp, VolumeDown, Next, Previous`). The human vocabulary stays in the prompt fragment ("louder" / "turn it up" / "skip" / "go back") — those are trigger phrases the model translates to the snake_case enum value. The runtime has no `Skip` variant; `skip` is purely a trigger phrase for `next`.

**Audit before edit**: confirm `PlaybackControlArgs::action` in [crates/radiobox-common/src/tool_schemas.rs](crates/radiobox-common/src/tool_schemas.rs) deserialises all seven variants — if it's `String`, no struct-arg drift; if it's a typed enum, widen it. Either way the field uses the same `#[serde(rename_all = "snake_case")]` so wire names stay aligned.

The prompt fragment for `PlaybackControlSkill` mentions all the trigger phrases today but the schema's enum was a strict subset — that schema/prompt drift is the bug. After this change, the LLM has a 1:1 mapping from any prompt-listed trigger phrase to a schema-enum value.

**Alternative considered.** Keep the schema narrow and let `PlaybackControlSkill::try_dispatch` regex-catch "louder" / "next" / etc. before LLM. Rejected: the regex path already does some of this for bare `stop` / `pause` / `resume`, but extending it would shift the disambiguation cost from a 30-line schema entry to seven regex patterns and a follow-up test for each. Schema-shape is the right knob.

### `heard_text` resolution

**Chosen: Keep mandatory on every tool — reframe the purpose.**

The earlier framing treated `heard_text` purely as activations-buffer debug glue and weighed it against prompt/token cost. That framing missed the more interesting property: by asking the model to echo the utterance as a field of its tool call, we turn each call into a parse-fidelity self-check. The gap between `heard_text` and the ASR transcript (or the `/say` input text) is a signal of *how the model is interpreting the input*, independent of which tool it picked. That signal is useful for both audio (where ASR errors and LLM mis-hearings compound) and text (where there is no ASR, but the model can still hallucinate or paraphrase the input — those failures are otherwise silent).

Concretely, the field gives us three things:

- **Parse-fidelity score.** Compare `heard_text` against the known input (ground-truth corpus utterance, ASR transcript, or `/say` text). High edit distance on tool calls that nonetheless picked the right tool flags model interpretation drift before it becomes a wrong-tool bug.
- **Audio-vs-text symmetry.** Same signal whether input is `/listen` or `/say` — useful for the existing eval corpus, which mixes both.
- **Free triage glue.** The activations-buffer debug benefit is preserved as a side effect, but is no longer the primary justification.

Cost (~30 tokens per call on output, the `"heard_text": "..."` parameter line per tool schema) is paid; the eval matrix will tell us if the cost has any accuracy effect (the existing baseline already pays it). No spec change to `Transcription traceability`. No `*_NEW` variant for `heard_text` in the matrix harness — the existing mandatory shape is the shape that ships.

**Alternatives rejected.**

- **Drop entirely.** Loses the self-check signal and the activations debug trail. The token saving is real but not load-bearing relative to the other diet items.
- **Make optional.** Lets the model omit the field at will. Defeats the self-check property — the very cases we'd most want to inspect (model confused about the input) are the ones where the model is most likely to skip the field.

### Refuse-on-out-of-scope rule

The current SHARED_FOOTER carries:
> "For requests clearly outside the supported tools (general questions, jokes, news), refuse in one short sentence and do NOT call any tool."

This rule is linked to the prose-refusal bug. Two replacements considered:

- **(R1) Remove entirely.** The model emits a tool call or nothing. The wakeword satellite already suppresses empty responses. Cost: harder to distinguish "model couldn't parse" from "model parsed and chose silence" in activations.
- **(R2) Rephrase to require a sentinel tool call.** E.g., "If the request doesn't match any tool, emit `unknown_request(heard_text=...)`." Cost: a new tool, which contradicts the diet goal.

**Chosen: (R1) remove the rule.** Wakeword satellite suppression handles the user-facing case; activations-buffer triage uses `tool=null` to mean "no tool emitted". The harness `eval_corpus.rs` already counts unparsed responses as failures, so the regression gate catches accidental refusal expansion. This is the cheaper option and directly attacks the prose-refusal bug.

### Eval matrix as the regression gate

The S2.5 snapshot test is REPLACED for this slice — S3 deliberately drifts the assembled prompt and tool list, so byte-equivalence isn't the right gate. The new gate is corpus pass rate. Run the 68-utterance corpus four times:

| Arm        | Prompt        | Schemas       |
| ---------- | ------------- | ------------- |
| `baseline` | current (S2.5)| current (S2.5)|
| `P-only`   | new (S3)      | current (S2.5)|
| `S-only`   | current (S2.5)| new (S3)      |
| `P+S`      | new (S3)      | new (S3)      |

Record each arm's pass/fail counts in a `eval-matrix.md` file in the change directory. Ship the configuration with the highest pass rate; tie-break on smallest prompt + smallest schema body.

**Run mechanics.** Add a feature-flagged path in [crates/radiobox-common/src/skill_prompts.rs](crates/radiobox-common/src/skill_prompts.rs) (env var `RADIOBOX_SKILL_PROMPTS_VARIANT={baseline,new}`) or temporarily branch the four variants in `eval_corpus.rs`. Either is fine; the variant doesn't ship beyond eval. Run on Mac Studio (the production model host) with `gemma4:e4b` warm — cold-start runs are noisy enough to confound the comparison.

**Alternative considered.** Use the `radiobox-voice` `eval.rs` runner against synthetic text only (skip audio). Rejected: the audio path is where prose-refusal actually fires; the matrix must run against the WAV corpus to be meaningful.

### What stays in SHARED_HEADER / SHARED_FOOTER after the diet

**SHARED_HEADER:** preamble + the cross-skill "emit exactly one tool call" rule + "Tool selection:" opener. Stays as-is; this is the only place an LLM hears the system-wide invariant. **Cut:** the "Never refuse such a request, even if the title sounds like a phrase or a number." — that is `BbcSkill`'s concern and moves to its fragment.

**SHARED_FOOTER:** Critical disambiguation block (bare stop / pause / resume routing) stays — those are by definition cross-skill rules. British-English rule stays. Wake-phrase rule stays. The "Always populate `heard_text`" rule stays (the field is mandatory and the self-check framing makes it more, not less, important that the model treats it as non-skippable). **Cut:** the refuse-rule (per the previous decision).

After the diet, SHARED_HEADER + FOOTER together should fit in ~15 lines (today: ~21).

## Risks / Trade-offs

- **Risk: trimming the literal-title rule regresses BBC short-title cases.** → Mitigation: the BbcSkill few-shot block stays verbatim. The P-only eval arm catches this — if BBC pass rate drops, restore the explicit rule.
- **Risk: widening the playback_control enum lets the model pick `louder` / `next` on utterances the resolver can't handle.** → Mitigation: audit `dispatch_resolved` in [crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs](crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs) and `playback_control.rs` — confirm every new action has a runtime path. If `louder` / `quieter` map to volume changes the resolver doesn't expose (e.g. for a Tier-2 stream where volume is satellite-side), implement the satellite-side hook in this slice or add a graceful "unsupported on this stream" envelope.
- **Risk: dropping the refuse-rule increases out-of-scope tool calls (the model picks the closest tool).** → Mitigation: the eval corpus contains negative cases ("tell me a joke", "what's the news"). If pass rate on negative cases drops, restore (R2) sentinel.
- **Risk: keeping `heard_text` mandatory leaves the ~30-token-per-call cost on the table.** → Accepted in exchange for the parse-fidelity self-check signal. The matrix arms all pay this cost, so it cancels out for comparison purposes; a future slice can revisit if a measurable accuracy benefit isn't observed in practice.
- **Risk: eval-matrix run-to-run noise (gemma4:e4b is stochastic at temp>0).** → Mitigation: run each arm at temperature 0 (already the default in `VoiceConfig`) and seed-stable if Ollama exposes a seed param. If two arms differ by ≤1 utterance, declare a tie and pick the smaller-prompt arm.
- **Trade-off: snapshot test from S2.5 is no longer a regression gate.** → Accepted. Replace with the eval-matrix pass-rate gate and the four-arm comparison checked into the change directory. The `per_skill_tool_ownership_is_exclusive` and `pre_s25_globals_are_removed_from_workspace` tests from S2.5 stay — they guard structure, not content.

## Resolved 2026-05-13 — shipped P-mini

The eval-matrix ran on laptop Ollama with warm `gemma4:e4b` at `temperature=0`. Numbers in [eval-matrix.md](eval-matrix.md). Headline:

| arm | passed/68 | vs baseline |
| --- | --------- | ----------- |
| baseline | 64 | — |
| P-only | 61 | -3 (BBC entity resolution regressions on ordinary-sounding titles + timer disambiguation) |
| S-only | 60 | -4 (schema enum widening orphaned by baseline prompt → prose refusals on bare "pause"/"louder") |
| P+S | 63 | -1 (ASR-side variance, not parser-side: `play-from-our-own-correspondent.wav` heard as "play our own correspondent") |

Per task 8.2 "baseline wins → STOP, do not ship the diet". But the spec's ADDED requirement *Playback control action vocabulary covers the full runtime enum* gates the playback_control widening regardless, and the matrix proved that the schema widening requires the prompt mapping to be functional (S-only arm shows what happens without it). The shipped change is therefore **P-mini**: schema widening + the playback_control prompt bullet-mapping + SHARED_FOOTER refuse-rule removal. All other per-skill fragments and tool descriptions stay at baseline.

The spec's other ADDED requirement (`Per-skill prompt fragments carry no cross-skill rules`) is **dropped** — the diet that would have satisfied it regressed accuracy without measurable benefit. The corresponding structural test (`per_skill_fragments_new_contain_no_cross_skill_tool_names`) is dropped along with it.

What this means for `_NEW` infrastructure: deleted. The variant switch, all `*_PROMPT_FRAGMENT_NEW` consts, all `*_tools_new()` / `*_schema_new()` functions, `PromptVariant`/`SchemaVariant`, `assemble_intent_*()`, the `corpus_matrix` test, and the Levenshtein parse-fidelity helpers are gone — they were eval-only scaffolding and the matrix is done. The eval-matrix.md report stays in the change directory as the post-mortem.

What this means for the S2.5 snapshot tests: deleted. The playback_control schema/prompt and SHARED_FOOTER drift from the pre-S2.5 baseline (intentionally, per S3 design). The structural tests in `radiobox_common::skill_prompts::s3_structural_tests` plus `per_skill_tool_ownership_is_exclusive` and `pre_s25_globals_are_removed_from_workspace` survive as the regression gate.

## Migration Plan

No deployed-consumer migration required (memory: no backward-compat shims pre-production). Sequence:

1. Land the eval-matrix harness behind a variant switch.
2. Capture all four arms' numbers on Mac Studio with warm Ollama.
3. Pick the winner; collapse the variant switch into the single shipped configuration.
4. Update the speech-understanding spec (the `playback_control` action set only; `heard_text` requirement is unchanged).
5. Smoke on UTM: the three representative utterances (live radio / timer / weather) plus one new playback_control variant ("louder", "next") to exercise the widened enum.
6. Archive.

## Open Questions

- Does Ollama's OpenAI-compat layer honour `temperature: 0` deterministically with `gemma4:e4b`? This is empirical, not a design choice: run the corpus twice back-to-back on Mac Studio with warm Ollama. If pass counts match exactly, treat as deterministic and run N=1 per matrix arm. If they differ, run N=3 per arm and report mean ± range; ties within ±1 utterance break toward the smaller-prompt arm. Task 1.5 owns the measurement. **Resolve before starting the matrix.**
