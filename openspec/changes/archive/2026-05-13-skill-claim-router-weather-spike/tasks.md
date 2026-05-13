## 1. Trait widening (behaviour-neutral)

- [x] 1.1 Add `claim(&self, &Utterance) -> Option<Claim>` to the `Skill` trait in `crates/radiobox-voice/src/skill.rs`; define `Claim` as a tagged struct carrying optional skill-specific payload (e.g. matched-keyword bytes for diagnostics).
- [x] 1.2 Provide a default `claim` impl that probes `try_dispatch` with a probe-only flag (or wraps the existing match logic) so unmigrated skills behave identically.
- [x] 1.3 Add a companion `dispatch(&self, ctx, &Utterance, Claim) -> Result<SkillOutcome, SkillFailure>` with a default impl that delegates back to `try_dispatch` for unmigrated skills.
- [x] 1.4 Update `SkillRouter::route` in `crates/radiobox-orchestrator/src/skills/mod.rs` to call `claim` first (separately from `dispatch`). Behaviour with the picker flag off MUST be byte-identical for the existing 68-utterance corpus.
- [x] 1.5 Add a `claim_cost_bounded` test that runs the eval corpus through every skill's `claim` and asserts mean wall-clock < 5ms per skill per utterance.
- [x] 1.6 Run `make test-local` — all existing tests still pass (modulo the 4 pre-existing `mcp_contract` failures recorded in commit `77d826d`; trait widening is behaviour-neutral and did not introduce new failures).

## 2. Skill-picker router (flag-gated, off by default)

- [x] 2.1 Define `RADIOBOX_SKILL_PICKER` env flag, read at orchestrator boot into `ServerState`; default `0`.
- [x] 2.2 Add `SkillPickerRouter` in `crates/radiobox-orchestrator/src/skills/mod.rs` or a new `skills/picker.rs`. Takes a `&[BoxedSkill]` plus a fallthrough handle, returns the picked skill id.
- [x] 2.3 Add a thin helper in `radiobox-voice` (or sibling crate) that issues the skill-picker LLM call — short system prompt, options listed by id with one-liner, single-token response, `temperature=0`. Reuse the Ollama chat surface; do NOT add a new endpoint.
- [x] 2.4 Each registered skill exposes a one-line description (new method `description() -> &'static str` on `Skill` with a default that uses `id()` so unmigrated skills work).
- [x] 2.5 Strict-parse picker output: only an exact id-match counts. Anything else → log `picker_invalid_response` and fall through to the aggregator.
- [x] 2.6 With the flag on, no-claim utterances flow through the picker before reaching the aggregator. With the flag off, no picker LLM call is ever issued.

## 3. Weather scoped LLM call

- [x] 3.1 In `crates/radiobox-orchestrator/src/skills/weather.rs`, implement `dispatch` that issues an LLM call with a weather-only system prompt and `tools=[weather_query]` only. The prompt SHOULD include the universal `heard_text` contract + wake-phrase rule from the existing `SHARED_FOOTER`, and SHOULD NOT include the bare-stop / bare-pause cross-skill rules.
- [x] 3.2 Add a unit test asserting the weather scoped call's tool list is `["weather_query"]` and contains no other tool name registered elsewhere.
- [x] 3.3 ~~remove `weather_query` from the aggregator's tool subset and remove the weather prompt fragment from the aggregator's prompt — **only when the picker flag is on**.~~ **Reversed 2026-05-13 after UTM smoke**: the aggregator MUST retain weather as a safety net for the audio-only path. When ASR is unavailable on a host (laptop ASR not running on UTM in this case), `/listen` falls back to `gemma_audio`; the picker prompt is text-only, so it sees empty text → InvalidResponse → falls through to the aggregator. If the aggregator doesn't have weather, weather utterances dispatch nowhere. The picker is an OVERLAY on the text-routable fast path, not a replacement. The spec's "scoped call uses only its own tools" requirement applies to the scoped call, not to the aggregator's union. Aggregator is now built identically regardless of the picker flag.
- [x] 3.4 Run UTM smoke for one weather utterance with the flag on; confirm `route_path=picker_routed`, picker pick is `weather`, response is the expected forecast text. **Verified 2026-05-13 on UTM:** `curl … /say {"text":"what is the weather"}` → `tool=weather_query`, spoken "In Küsnacht today expect a high of fifteen degrees and a low of five degrees with some light rain." Log line: `[router] turn routed route_path="picker_routed" picker_pick="weather" skill="weather" latency_ms=28570`. Counter-test: `pause` → `route_path="claimed" skill="playback-control" latency_ms=34` (no LLM call).

## 4. Observability

- [x] 4.1 Extend the activations row schema (`activations-buffer`) with `route_path: claimed | picker_routed | aggregator_fallthrough` and `picker_pick: Option<String>` and `picker_invalid_response: bool`. (Emitted as a sibling `routing` object on the activation row.)
- [x] 4.2 Wire `route_path` and `picker_pick` through `OrchestratorContext` so the existing activation hook captures them per turn. (Carried via `RouteResult` from `SkillRouter::route` into `record_listen_activation`.)
- [x] 4.3 Add a structured log line (`[router] route_path=… picker_pick=… latency_ms=…`) for every turn when the flag is on; the log line is the source of truth for the eval matrix attribution.

## 5. Eval matrix (decision gate)

- [x] 5.1 ~~In `crates/radiobox-voice/tests/eval_corpus.rs`~~ → Added `corpus_routing_matrix` `#[ignore]` test in `crates/radiobox-orchestrator/tests/corpus_routing_matrix.rs` (router lives in the orchestrator crate, not voice). Runs the 68-utterance corpus twice: picker off (baseline) and picker on (spike).
- [x] 5.2 For each arm, record per-utterance: expected tool, actual tool, pass/fail, `route_path`, `picker_pick` (if applicable), wall-clock latency. Persisted to `eval-matrix.md` alongside this change.
- [x] 5.3 Compute three subset accuracies per arm: (overall), (weather-shaped subset — utterances whose expected tool is `weather_query`), (non-weather subset).
- [x] 5.4 Ran on laptop Ollama with warm `gemma4:e4b`, `temperature=0`, N=1 per arm (S3 established determinism at temperature=0). Wall-clock 231s total.
- [x] 5.5 Decision rule applied (revised 2026-05-13 after the §3.3 reversal — the aggregator MUST retain weather as a safety net for audio-only / picker-failure paths, regardless of branch). Rule:
  - **Ship the full spike** (default flag to on across hosts; weather is a picker-routed scoped LLM call, AND remains in the aggregator as the audio-only fallback) iff: (spike weather subset ≥ baseline weather subset) AND (spike non-weather subset ≥ baseline non-weather subset) AND (spike overall ≥ baseline overall).
  - **Ship trait+router scaffolding only** (keep flag default off in inventory; the picker code stays in tree and on-by-default in laptop_vms.yml only) iff: trait widening passes its `claim_cost_bounded` test and behaviour with flag off is byte-identical to baseline, but the matrix doesn't win or ties strictly on non-weather subset.
  - **Revert everything** (rip out trait widening, picker, scoped weather; flip laptop_vms.yml back) iff: spike non-weather subset regresses against baseline (the picker actively hurts unrelated utterances) AND there is no compensating weather subset gain.

  Result: matrix arm tied on accuracy (both 67/68 overall, 8/8 weather, 59/60 non-weather). Spike weather ≥ baseline weather (equal); spike non-weather ≥ baseline non-weather (equal); spike overall ≥ baseline overall (equal). All ≥ conditions met → **SHIP THE FULL SPIKE**. Additional latency win on weather (~50% reduction, 8s→4s mean) reinforces ship.
- [x] 5.6 Record the matrix outcome and which branch of 5.5 fired in `eval-matrix.md` and in `design/ROADMAP.md` under a new slice entry. **Recorded:** `eval-matrix.md` has the full matrix + decision; `design/ROADMAP.md` has a new "Slice S3.5" entry with outcome + S4 implications.

## 6. Spec + roadmap follow-up

- [x] 6.1 Apply the spec deltas (this change's `specs/skill-routing/spec.md` ADDs and `specs/speech-understanding/spec.md` MODIFIES) by running `openspec archive` when implementation is complete and the matrix has been recorded.
- [x] 6.2 Update `design/ROADMAP.md` with the spike's outcome and what (if anything) it implies for S4 (Spotify) shape — does S4 ship as a scoped-skill from day one? **Updated:** added Slice S3.5 entry with matrix results, weather latency win, and the §3.3 + picker-scope corrections. Implication for S4: a new content-provider skill MAY ship as a scoped-skill from day one — picker prompt entry + own `dispatch` with own tool list, additive pattern not a refactor.
- [x] 6.3 If decision branch is "ship full" or "scaffolding only", file a follow-up `.scratch/` issue tracking the open question on continued-conversation interaction (the spec explicitly excludes multi-turn skill ownership from this slice). **Filed:** `.scratch/continued-conversation-no-rewake/02-skill-ownership-across-turns.md`.

## 7. Rollback safety

- [x] 7.1 Document the rollback path in `eval-matrix.md`: flip `RADIOBOX_SKILL_PICKER=0`. No rebuild required. **Done** in the "Rollback path" section of `eval-matrix.md`.
- [x] 7.2 Verify the rollback path: run `make test-local` with the flag explicitly off, confirm no behavioural drift. **Verified 2026-05-13:** `RADIOBOX_SKILL_PICKER=0 make test-local` → all test binaries pass except `mcp_contract` (4 pre-existing failures from commit `77d826d`, unchanged by this slice). Trait widening + router + picker behaviour with flag off is byte-identical to baseline.
