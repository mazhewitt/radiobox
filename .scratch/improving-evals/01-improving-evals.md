# Improving evals (incl. assessing Microsoft Vally)

Status: done (implemented 2026-11-13) — was: unit 1 landed 2026-11-13; remaining: unit 2 (Option B: JSONL results, RADIOBOX_EVAL_RUNS, eval-compare.py) — was: ready-for-agent (refined 2026-11-11, Maz — **drop Vally; staleness clean-up + Option B (JSONL results, `RADIOBOX_EVAL_RUNS`, compare script)**; runs after corpus-replay-per-quant-ci-gating unit 1) — was: needs-triage
Reported: 2026-10-10
Reporter: mazda (asked for an analysis of moving our evals to Microsoft's Vally framework)

## Problem

Our model evals are scattered, scored by hand-rolled code in three languages,
and leave no durable record:

- Every live-model eval prints to stdout/stderr only. The exceptions are the
  routing-matrix markdown writer, whose target paths are now stale (see below),
  the corpus-replay capture mode, which rewrites its own fixture, and scratch
  JSON. No trend tracking exists outside the turn-audit daily metrics in Loki.
- Nothing measures run-to-run nondeterminism systematically. Gemma drifts 1–2
  rows between instances. `probe_utterances.rs` is a manual stand-in.
- A/B decisions (`corpus_routing_matrix.rs`, 964 lines) are bespoke per change.
- No LLM eval runs in CI or `test-local`/`test-all`. All of them are
  `#[ignore]`/env-gated, and the runner question is parked in
  `.scratch/corpus-replay-per-quant-ci-gating/`.

## Current eval inventory (2026-10-10)

Shared dataset: `sounds/manifest.toml` (91 entries: WAV + ground-truth
transcript + tool/entity/episode/expect_unresolved).

| # | Harness | Evaluates | Scoring | Invocation |
|---|---------|-----------|---------|------------|
| 1 | `crates/radiobox-voice/src/eval.rs` + `tests/eval_corpus.rs` | Ollama intent via `radiobox_voice::intent()` (text-only), plus LLM ranker cases | exact tool, case-insensitive entity, episode norm; ≥0.80 corpus floor | `cargo test -p radiobox-voice --test eval_corpus -- --ignored` |
| 2 | `crates/radiobox-voice/tests/corpus_replay.rs` | aggregator tool routing, pinned to Mac Studio `gemma4:e4b-nvfp4` | exact tool vs baseline + `KNOWN_V1_DIVERGENCES` allowlist | `RADIOBOX_RUN_CORPUS_REPLAY=1` |
| 3 | `crates/radiobox-voice/tests/help_closed_loop.rs` | taught help phrasings route to claimed tool | exact tool, 100% | `RADIOBOX_RUN_HELP_CLOSED_LOOP=1` |
| 4 | `crates/radiobox-voice/tests/near_miss_lights.rs` | lights zone/colour synonyms, negatives | zone + negatives hard 100%, colour soft ≥1 | `--ignored` |
| 5 | `crates/radiobox-orchestrator/tests/corpus_routing_matrix.rs` | full `SkillRouter::route` across A/B arms | per-row tool accuracy → coded SHIP/REVERT rules | `--ignored`, 10–30 min |
| 6 | `crates/radiobox-orchestrator/examples/eval_picker_on_activations.rs` | TF-IDF picker classifier on 62 activation files | accuracy, sub-threshold rate, confusion | manual, offline |
| 7 | `crates/radiobox-asr-server/src/bin/eval_asr.rs` | whisper.cpp ASR accuracy + latency | verbatim/normalised match; p50 ≤1300 ms, p95 ≤1500 ms, timeouts ≤15% | manual, `--features eval-harness` |
| 8 | `crates/radiobox-asr-client/tests/spotify_corpus_transcripts.rs` | ASR on Spotify artist names | WER ≤0.35 per clip | `RADIOBOX_ASR_URL` gated |
| 9 | `crates/radiobox-orchestrator/tests/level4_e2e.rs` | snapshot integrity only (live driver removed) | structural | CI + test-local |
| 10 | `scripts/eval-orchestrator.py` | deployed orchestrator end-to-end via `/listen` | mirrors eval.rs | manual |
| 11 | `tools/turn_audit/` | real household turns, nightly on Mac Studio | heuristic taxonomy, no LLM judge | LaunchDaemon |
| 12 | wake-word: `tools/turn_audit/src/wake_*.py`, `.scratch/wake-false-activation-reduction/verifier-exp1/` | OWW replay, verifier LR | reproduction rate, ROC AUC, rejection at fixed loss | manual |
| — | spikes: `bench_nvfp4.rs`, `probe_utterances.rs`, `prompt_growth_smoke.rs`, `scripts/spike-*.py`, `.scratch/voice-help/eval/run_eval.py` | latency/accuracy A/Bs | various | manual, disposable |

No resolver search-quality eval exists. Ranking is pinned only by vitest
characterisation tests.

### Staleness found during the inventory

- `corpus_replay.rs` header says 55 rows; the fixture has 64.
- `corpus_routing_matrix.rs` writes `eval-matrix.md` into
  `openspec/changes/<change>/` directories that are now archived, so a re-run
  would panic.
- Level-4 snapshot regen instructions (`RADIOBOX_UPDATE_SNAPSHOTS=1`, the
  `live-pipeline` feature, `TEST_STRATEGY.md:259`) are dead.
- `prompt_growth_smoke.rs` still uses the removed audio intent path.
- `scripts/eval-orchestrator.py` defaults to the old UTM VM `192.168.64.5`.
- `scripts/spikes/*` hardcode an old `/Users/mazdahewitt/...` path.

## Option A: adopt Microsoft Vally

[Vally](https://microsoft.github.io/vally/) (`@microsoft/vally`, MIT, v0.18.0,
first release 2026-04-29) runs a Stimulus → Executor → Trajectory → Graders →
Score pipeline.

- Specs live in `evals/**/eval.yaml`.
- Stimuli are **inline only**: no external JSONL/CSV datasets.
- Built-in executors are `copilot-sdk` (Copilot agent, BYOK to
  Azure/OpenAI/Anthropic/OpenAI-compatible) and `mock`. **There is no HTTP or
  CLI executor.** Custom executors are TypeScript
  (`execute(stimulus, options): Promise<Trajectory>`).
- It ships 36 graders, mostly agent-shaped (files, diffs, tool calls, output
  regex). LLM judges (`prompt`, `panel`) take a `judge_provider` that can be
  any OpenAI-compatible endpoint, so Ollama works.
- Custom graders are TS plugins (`--grader-plugin`).
- Results persist to `results.jsonl` plus markdown reports and OTel traces.
- `grade` re-scores saved runs without re-executing them; `experiment` and
  `compare` support A/B runs; `--runs K` gives pass@k, pass^k and flakiness.
- Thresholds are **per stimulus**; there is no corpus-level gate.
- Requires Node ≥22.14. The getting-started guide assumes a Copilot
  subscription; whether that is needed with a custom executor is **unverified**.

### Fit per harness

- **Good fit** (text in, tool/entity out, exact match): #1 (and ranker cases),
  #2, #3, #4, #5. #5 maps naturally onto `experiment`/`compare`.
- **Awkward**: #7 and #8 (ASR). They need an audio-capable custom executor, a
  WER grader, and corpus-level p50/p95 gates.
- **Don't move**: #6 picker classifier, #9 snapshots and other offline
  `cargo test` checks, #11 turn audit (observational, nothing to execute), #12
  wake-word (ML train/eval, not stimulus→trajectory), and the resolver
  characterisation tests.

### Work estimate for the good-fit group: ~4–6 days

1. **Probe entry point (~1 d).** Add a Rust bin or orchestrator dry-run
   endpoint that takes a transcript and returns
   `{tool, entity, picker decision, latency, tokens}` JSON. It would call
   `intent()`, `ollama::chat` (aggregator) or `SkillRouter::route` with
   `dry_run`.
2. **Custom Vally executor (~1 d).** A TS package, probably alongside
   `resolver/` since that is our existing Node toolchain. It maps the probe
   response to a trajectory (`tool_call` event, `wallTimeMs`, token usage).
3. **Dataset generator (~0.5 d).** Generate `eval.yaml` from
   `sounds/manifest.toml` and the corpus-replay JSON, because stimuli must be
   inline. Add a sync check so the generated files can't drift.
4. **Custom graders (~1 d).** Port `eval.rs` `outcome_for`: tool match,
   case-insensitive entity, `playback_control` action, episode normalisation,
   `expect_unresolved`, and the divergence allowlist. **Main cost:** this
   creates a second scoring implementation in TS unless the Rust one is
   retired.
5. **Corpus-level gates (~0.5–1 d).** The 0.80 floor and the near-miss
   hard/soft split need a custom reporter or a wrapper script over
   `results.jsonl`.
6. **Wiring (~0.5 d).** A `make eval` target, Ollama URL/model pinning, docs.

### Gains

- Persisted, comparable results, which fixes the stdout-only and stale-writer
  gaps.
- pass@k and flakiness target the observed Gemma drift directly.
- Re-grading without re-running.
- `compare` could replace most of the bespoke routing-matrix code.

### Costs

- Duplicate scoring logic (Rust and TS).
- A Node dependency for evals.
- A 0.x framework with fortnightly releases, so expect API churn.
- Most features (files, diffs, skills, Copilot) target coding agents, not our
  classifier-shaped pipeline.
- It does **not** answer the CI runner question in
  `.scratch/corpus-replay-per-quant-ci-gating/` (where Ollama runs).

## Option B: improve the Rust harness in place (~1 day)

Teach `eval.rs` to write JSONL results (per row: input, expected, actual,
latency, model, quant, Ollama version, git rev), add a `--runs N`
flakiness loop, and add a small compare script. This gets roughly 70% of
Vally's benefit for this repo with no new framework and a single scoring
implementation.

## Recommendation

Time-box a **Vally pilot (~2 d) on `corpus_replay` only**. It has the cleanest
dataset and an existing pinned baseline. Run it alongside the Rust harness
across a couple of model/prompt changes. Adopt Vally only if
`compare`/pass@k actually changes a decision; otherwise do Option B. Either
way, fix the staleness list above.

Leave ASR, wake-word, picker classifier, turn audit and offline `cargo test`
checks where they are.

## Open questions

- Does Vally run with a custom executor and no Copilot subscription?
- Could the `program` / `run-command` graders shell out to a Rust scorer? That
  would avoid duplicating `outcome_for` in TS. The docs don't describe them.
- Is an LLM judge wanted anywhere? Candidates are voice-help mode-B composed
  answers and TTS response phrasing. Nothing uses one today.

## References

- https://microsoft.github.io/vally/concepts/how-it-works/
- https://microsoft.github.io/vally/reference/eval-spec/
- https://microsoft.github.io/vally/reference/graders/
- https://microsoft.github.io/vally/guides/writing-custom-executors/
- https://microsoft.github.io/vally/guides/writing-custom-graders/
- https://libraries.io/npm/@microsoft%2Fvally

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decisions (Maz)

- **Drop Vally.** It has no corpus-level gate, it would need a second scoring implementation in
  TypeScript, and it doesn't answer the "where does it run" question. The missing piece, a
  drift gate, is now `corpus-replay-per-quant-ci-gating`, which is refined and goes first.
- **Do Option B and fix the stale-harness list** instead.

### Unit 1 — staleness clean-up (after `corpus-replay-per-quant-ci-gating` unit 1)

Re-check each item against current code first. Some may already be fixed: drop those and say
so in Comments.

- `corpus_replay.rs` header row count. Skip this if the corpus-replay unit already fixed it.
- `corpus_routing_matrix.rs` writes `eval-matrix.md` into archived `openspec/changes/<change>/`
  directories. Move the output to a gitignored `target/evals/` path (or an env-given path) so a
  re-run doesn't panic.
- The level-4 snapshot regen instructions are dead: `RADIOBOX_UPDATE_SNAPSHOTS=1`, the
  `live-pipeline` feature, and `TEST_STRATEGY.md:259`. Delete them or correct them.
- `prompt_growth_smoke.rs` uses the removed audio intent path. Port it to the text path, or
  delete it if nothing reads it.
- `scripts/eval-orchestrator.py` defaults to the old UTM VM `192.168.64.5`. Change the default
  to the `radiobox-vm` host name or an env var.
- `scripts/spikes/*` hardcode `/Users/mazdahewitt/...`. Make the paths repo-relative.
- Tests: the existing suites stay green. Run each touched harness once (env-gated runs against
  the Studio's Ollama where they need it) and record that in Comments.

### Unit 2 — Option B: durable results and a flakiness loop (`radiobox-voice`)

- Add one small results writer shared by `eval_corpus` (harness #1) and `corpus_replay`
  (harness #2).
- It writes one JSONL row per case to gitignored `target/evals/<harness>/<timestamp>.jsonl` with:
  - input, expected, actual, pass, latency_ms;
  - model, digest, Ollama version, git rev, run index.

  It reuses the stamp fetch from the corpus-replay unit.
- `RADIOBOX_EVAL_RUNS=N` repeats the corpus N times. The summary prints, per row, how many runs
  disagreed (flakiness).
- Add a compare script: `scripts/eval-compare.py a.jsonl b.jsonl` prints the rows that changed
  plus pass counts.
- Tests:
  - writer unit tests: row shape, and the stamp fields are present;
  - the flakiness count, on a fake runner that disagrees on purpose;
  - compare-script tests on two tiny JSONL fixtures.
- No new framework and no CI wiring here. The gate lives in the corpus-replay issue.

## Comments

### 2026-11-13 (scratch-loop, opus-implementer + adversarial-critic) — unit 1 landed

- Dropped: `corpus_replay.rs` header row count (already fixed by the corpus-replay unit). `grep mazdahewitt scripts` and `grep 'live-pipeline\|RADIOBOX_UPDATE_SNAPSHOTS'` over `TEST_STRATEGY.md` and `crates/` now find nothing.
- Eval matrix output: `corpus_routing_matrix.rs` splits `eval_out_dir()` into a pure `resolve_eval_out_dir(Option<OsString>)` plus an env/`create_dir_all` wrapper. Reports go to gitignored `target/evals/` (override `RADIOBOX_EVAL_OUT_DIR`); the three report names are consts.
- Level-4 snapshot headers, `level4_e2e.rs` comments and `TEST_STRATEGY.md` corrected. `prompt_growth_smoke.rs` deleted, with its unused deps dropped from radiobox-voice Cargo.toml and Cargo.lock updated. `eval-orchestrator.py` defaults to `radiobox-vm`. Spike scripts use repo-relative `sounds` paths.
- Tests added (plain `#[test]`, run in `make test-local`): `corpus_routing_matrix::eval_out_dir_defaults_to_gitignored_target_evals`, `eval_out_dir_honours_env_override`, `matrix_reports_land_in_eval_out_dir_with_distinct_names`.
- Mutation check: 3 mutations inside the diff, all red. Critic retry finding (output path change not covered by a test in test-local) was fixed, not rebutted: mutating the s37 path to `join("MUTATED.md")` fails the new test (exit 101); file restored.
- Run: live s37 run against local Ollama wrote `target/evals/eval-matrix-s37.md` (48 KB). Focused test 5 passed, 3 ignored. Gate: `make test-local` exit 0.
- Deferred: unit 2.

### 2026-11-13 (scratch-loop, opus-implementer + adversarial-critic) — unit 2 landed

- Added `crates/radiobox-voice/src/results.rs`: shared JSONL writer used by `eval_corpus` and `corpus_replay`. One row per case under gitignored `target/evals/<harness>/<timestamp>.jsonl` with case, input, expected, actual, pass, latency_ms, model, digest, Ollama version, git rev, run index.
- `RADIOBOX_EVAL_RUNS=N` repeats the corpus N times; unset means one run. The summary prints `N flaky row(s)` and per row `row <case>: n/runs runs disagreed`.
- `scripts/eval-compare.py a.jsonl b.jsonl` prints changed rows and pass counts.
- Critic findings (duplicate inputs collapsing into one key) fixed, not rebutted: every row now carries a `case` index and flakiness and compare match on it. Old files without `case` fall back to (input, occurrence, run).
- Tests: results::tests::duplicate_inputs_are_counted_per_row_not_per_string, writer_emits_one_row_per_case_with_all_fields, eval::tests::report_maps_to_result_cases, test_eval_compare duplicate-input and no-case-fallback tests.
- Mutation check: 5 mutations, all red. Gate: `make test-local` exit 0. No live-model run. No pass/fail logic changed.
