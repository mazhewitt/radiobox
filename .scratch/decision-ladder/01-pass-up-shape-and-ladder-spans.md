# Every routing step says "decided" or "pass it up", and each pass-up is recorded

Status: deferred (2026-11-24, Maz: comes after the Kev ranker change `kev-ranker` has landed; it then needs one refinement pass — the test surface below is an outline — before it is ready-for-agent)
Priority: medium
Reported: 2026-11-24
Reporter: mazda (decision D2 of `README.md`), written up by claude
Related: `README.md` (the ladder design and its decisions), `openspec/specs/skill-routing/spec.md`

## What

Routing already runs as a cascade: regex claim → classifier picker (TF-IDF, threshold
0.7) → Gemma picker → scoped LLM → aggregator. Each step has its own way of saying it
is not sure, and none of them is recorded in a common form. Before any threshold is
moved or Kev is put on the picker's LLM leg, make the hand-offs visible.

## Decision (Maz, 2026-11-24)

- Each routing step returns `Decided(x)` or `PassUp(reason)`.
- Every pass-up is recorded on the turn's span: `ladder.step` (the step that passed the
  turn up) and `ladder.pass_up_reason`, and the step that finally decided.
- **No behaviour change.** The same turns route to the same skills.
- The span data then decides step 3 of the ladder (Kev on the picker's LLM leg).

## Outline (refine before handing to an agent)

- Find where the hybrid picker and the cascade are composed (start from
  `RADIOBOX_SKILL_PICKER_KIND=hybrid` and `pick_skill` in
  `crates/radiobox-voice/src/ollama.rs`), and name the steps once, in one enum.
- The reasons are a closed set, for example `no_regex_match`, `below_threshold`,
  `llm_no_tool`, `llm_error`. Free text does not go on the span.
- Test surface: the existing routing corpus tests must pass unchanged (that is the
  proof of "no behaviour change"); new tests assert the span attributes for one turn
  that stops at each step.
- Spec: a scenario in `skill-routing` for the recorded hand-off.

## Comments
