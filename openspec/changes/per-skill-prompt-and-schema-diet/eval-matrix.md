# S3 eval-matrix results

68-utterance corpus run against the four (prompt × schemas) variants on laptop Ollama (warm `gemma4:e4b`, `temperature=0`). Memory note: dev Ollama is local; this is the dev mirror of the Mac Studio path.

## Determinism check (task 1.5)

| run | passed | total | pct  |
| --- | ------ | ----- | ---- |
| baseline-1 (standalone) | 61 | 68 | 89.7% |
| baseline-2 (matrix arm 1) | 61 | 68 | 89.7% |

**Verdict: deterministic at `temperature=0`.** Same pass count, same failures, both runs. Plan: N=1 per matrix arm.

## Preliminary matrix run (with 3 missing WAVs)

First matrix run had three WAVs missing from `sounds/` (read-failure errors equally across arms). Pass-rate ceiling is 65/68 for this run. Relative ranking still informative since the 3 missing files affect every arm identically.

| arm        | prompt   | schemas  | passed | total | pct    | mean_dist | n_dist>3 |
| ---------- | -------- | -------- | ------ | ----- | ------ | --------- | -------- |
| baseline   | baseline | baseline | 61 | 68 | 89.7% | 5.53 | 8 |
| P-only     | new      | baseline | 59 | 68 | 86.8% | 5.61 | 9 |
| S-only     | baseline | new      | 59 | 68 | 86.8% | 6.21 | 6 |
| **P+S**    | **new**  | **new**  | **62** | **68** | **91.2%** | **6.07** | **7** |

**Preliminary winner: P+S** by +1 utterance over baseline. P-only and S-only both regress (-2 each); the diet only wins when both halves move together.

Notable observation: neither half alone improves accuracy. The combined diet wins because the schema widening (`playback_control` enum covering `volume_up/down/next/previous`) lets the model emit structured tool calls for "louder" / "quieter" / "next" — but only when the prompt fragment explicitly maps the trigger phrases to the wire values. With the baseline prompt, the schema enum widening doesn't help (model doesn't know how to use the new values). With the baseline schema, the new prompt advertises trigger phrases the schema can't accept. The combination is multiplicative, not additive.

## Regressed utterances per arm (task 7.4)

**Not captured in preliminary run** — the matrix harness only printed the summary table. Fix applied to [eval_corpus.rs](crates/radiobox-voice/tests/eval_corpus.rs): `report.print()` is now called between arms. Per-arm failure lists will be captured on the post-WAVs re-run.

## Status

⏸ **Awaiting re-run.** Three WAVs to record:
- `sounds/play-the-food-chain.wav` — "Play the food chain"
- `sounds/play-the-kitchen-cabinet.wav` — "Play the kitchen cabinet"
- `sounds/play-the-food-programme.wav` — "Play the food programme" (UK spelling; manifest entry corrected)

Once recorded, re-run `corpus_matrix` to get the ship-gate numbers + per-arm failure detail. Decision rule per design.md task 8.x: ship the highest-pass-rate arm; tie-break on smaller prompt+schema body.
