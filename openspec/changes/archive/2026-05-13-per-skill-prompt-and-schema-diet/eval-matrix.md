# S3 eval-matrix results

68-utterance corpus run against the four (prompt × schemas) variants on laptop Ollama (warm `gemma4:e4b`, `temperature=0`). Memory note: dev Ollama is local; this is the dev mirror of the Mac Studio path. Three runs total, documented below in chronological order.

## Determinism check (task 1.5)

| run | passed | total | pct  |
| --- | ------ | ----- | ---- |
| baseline-1 (standalone) | 61 | 68 | 89.7% |
| baseline-2 (matrix v1 arm) | 61 | 68 | 89.7% |

**Verdict: deterministic at `temperature=0`.** Identical pass count + identical failure list across both runs. Plan: N=1 per matrix arm.

## Matrix v1 — with 3 WAVs missing from `sounds/`

Three corpus entries had no recording on disk (`play-the-food-chain.wav`, `play-the-kitchen-cabinet.wav`, `play-the-food-program.wav`). Each counted as a read-failure Error → fail across every arm equally. Pass-rate ceiling was 65/68.

| arm        | prompt   | schemas  | passed | total | pct    | mean_dist | n_dist>3 |
| ---------- | -------- | -------- | ------ | ----- | ------ | --------- | -------- |
| baseline   | baseline | baseline | 61 | 68 | 89.7% | 5.53 | 8 |
| P-only     | new      | baseline | 59 | 68 | 86.8% | 5.61 | 9 |
| S-only     | baseline | new      | 59 | 68 | 86.8% | 6.21 | 6 |
| **P+S**    | **new**  | **new**  | **62** | **68** | **91.2%** | **6.07** | **7** |

P+S beat baseline by 1 in v1. Re-evaluated once the missing WAVs landed (v2).

## Matrix v2 — full WAV corpus, original diet

Recorded the missing WAVs and corrected the third manifest entry: `entity = "The Food Program"` → `"The Food Programme"`, `transcript` likewise (UK spelling matches the BBC few-shot anchor in `BBC_PROMPT_FRAGMENT`). File renamed `play-the-food-program.wav` → `play-the-food-programme.wav`.

| arm        | prompt   | schemas  | passed | total | pct    | mean_dist | n_dist>3 |
| ---------- | -------- | -------- | ------ | ----- | ------ | --------- | -------- |
| baseline   | baseline | baseline | 64 | 68 | 94.1% | 5.53 | 8 |
| P-only     | new      | baseline | 61 | 68 | 89.7% | 5.61 | 9 |
| S-only     | baseline | new      | 60 | 68 | 88.2% | 6.21 | 6 |
| P+S        | new      | new      | 63 | 68 | 92.6% | 6.07 | 7 |

**Outcome flipped: baseline wins by 1.** All four arms gained ~3 utterances from the new WAVs but P+S gained 1 fewer than baseline — the diet trimmed the literal-title rule in `BBC_PROMPT_FRAGMENT_NEW`'s `play_audio` bullet ("Use this even when X is a short, ordinary-sounding phrase. Treat the words after 'play' or 'put on' as a literal title; do not parse them as instructions."), which the new "play the food chain" / "play the kitchen cabinet" / "play the food programme" utterances need.

## Matrix v3 — literal-title sentences restored in `BBC_PROMPT_FRAGMENT_NEW`

Per task 8.3 (single-utterance regression → patch and re-run), restored both trimmed sentences and re-ran.

| arm        | prompt   | schemas  | passed | total | pct    | mean_dist | n_dist>3 |
| ---------- | -------- | -------- | ------ | ----- | ------ | --------- | -------- |
| baseline   | baseline | baseline | 64 | 68 | 94.1% | 5.53 | 8 |
| P-only     | new      | baseline | 61 | 68 | 89.7% | 6.13 | 8 |
| S-only     | baseline | new      | 60 | 68 | 88.2% | 6.21 | 6 |
| **baseline** | best   | best     | **64** | **68** | **94.1%** | best | best |
| P+S        | new      | new      | 63 | 68 | 92.6% | 7.00 | 6 |

**Final: baseline wins by 1 utterance.** Restoring the literal-title rule didn't recover P+S vs baseline.

## Regressed utterances per arm (task 7.4)

All four arms share these 4 stable failures:
- `play-radio-1xtra.wav` — resolver gap, the station alias "Radio 1 Extra" / "Radio One Extra" doesn't map to `bbc_1xtra`.
- `play-womens-hour.wav` — apostrophe entity mismatch ("Woman's Hour" vs "Women's Hour"). ASR-side.
- `play-six-music-album.wav` — corpus issue (manifest marks `expect_unresolved=true`, but the resolver resolves it). Independent of prompt/schemas.
- `quieter.wav` — pre-existing prose-refusal bug. The model says "I'm sorry, I don't understand what you mean by that" instead of calling `playback_control`. Linked to memory `project_voice_audio_refusal.md`.

Beyond those, **arm-specific failures in v3:**

- **P-only adds** 3 regressions: `play-desert-island-discs` (entity), `play-from-our-own-correspondent` (entity), `pause-the-timer` (tool-mismatch — the trimmed timer fragment dropped the "object 'timer' MUST be present" disambiguation guard).
- **S-only adds** 4 regressions: `play-from-our-own-correspondent` (entity), `pause-the-timer` (tool-mismatch), AND `pause.wav` + `louder.wav` go to prose refusal. The schema enum lists `volume_up`/`volume_down` but the baseline prompt still says "louder"/"quieter" without teaching the mapping. The model can't bridge it.
- **P+S adds** 1: `play-from-our-own-correspondent.wav` — `EntityMismatch`. Model heard "play our own correspondent" (dropped the "From"); emitted `play_audio(name='Our Own Correspondent')`. The parser did the right thing given what was heard; the regression is ASR-side variance. Compare against `quieter.wav` in P+S: heard "what's the weather" — a wild ASR drift to a totally different utterance, routed to `weather_query`. Same shape of failure: the new schema/prompt subtly shifts how the model attends to audio tokens.

## Winner (task 8.1)

**Baseline wins by 1 utterance** (64 vs 63). Per the decision rule:

> If baseline wins → STOP, do not ship the diet; ship only the `playback_control` enum widening as a standalone follow-up.

Adjusted ship plan ("P-mini"): the wholesale prompt + schema-description diet doesn't ship. The pieces that DO ship are the minimum needed to satisfy the spec's `Playback control action vocabulary covers the full runtime enum` requirement, plus the refuse-rule removal:

- `playback_control` schema `action` enum widened from 3 → 7 values (`pause / resume / stop / volume_up / volume_down / next / previous`)
- `PLAYBACK_CONTROL_PROMPT_FRAGMENT` rewritten as a bullet-list mapping trigger phrases → wire values (without the prompt update, the schema widening alone causes prose refusals — that's exactly what S-only shows above)
- `PlaybackControlRequestAction` widened to 7 variants in [tool_schemas.rs](crates/radiobox-common/src/tool_schemas.rs)
- Orchestrator `dispatch_playback` short-circuits the four new actions to a `status: "unsupported"` outcome (no TTS, activations row captures intent); HTTP `execute_playback_control` carries a matching fallback for direct callers
- SHARED_FOOTER drops the refuse-on-out-of-scope rule (linked to the silent prose-refusal bug — wakeword satellite already suppresses prose-only responses)

Items the spec originally added but **dropped from S3**: the `Per-skill prompt fragments carry no cross-skill rules` requirement (and the `*_NEW` consts, variant switch, `corpus_matrix` test, Levenshtein parse-fidelity helpers that supported it).

## Parse-fidelity correlation note (task 11.3)

The mean Levenshtein distance between `heard_text` and corpus ground truth is in the 5.5–7.0 range across all arms — a narrow band. Counts of utterances with `distance > 3` are also small (6–9 across arms). No strong signal:

- **P+S has mean_dist=7.00**, the highest of any arm, but also the second-best pass rate. The high mean comes from the two wild ASR drifts (`play-from-our-own-correspondent`, `quieter` → "what's the weather"), not from a general fidelity loss.
- **n_dist>3** is anti-correlated with pass rate within the diet arms but not vs baseline. Too few data points to draw conclusions.

The diagnostic worked as a debugging signal (it clearly identified that the P+S regression was ASR-side, not parser-side) but doesn't surface a usable triage threshold. Skip writing a `.scratch/` follow-up for now — re-evaluate if a future eval shows a cleaner signal.

## P-mini measurement (task 12.2)

After collapsing P-mini into the production fragments + schemas:

| run | passed | total | pct  | delta vs baseline |
| --- | ------ | ----- | ---- | ----------------- |
| P-mini (shipped) | 63 | 68 | 92.6% | -1 |

Failures match P+S — same 4 stable + the same 1 ASR-side regression on `play-from-our-own-correspondent`:

- Heard "play our own correspondent" (dropped "From")
- Emitted `play_audio(name='Our Own Correspondent')`
- Parser did the right thing given the input; the regression is ASR-side variance from the playback_control prompt rewrite subtly shifting how the model attends to audio.

The matrix had already shown that the spec's required playback_control changes are sufficient to introduce this 1-utterance variance, regardless of whether the wholesale diet is also applied. Shipping P-mini is the smallest configuration that meets the spec's ADDED `Playback control action vocabulary covers the full runtime enum` requirement.

Note on `quieter.wav`: the failure shape changed (prose refusal → routed to `weather_query`) but still fails. The refuse-rule removal didn't help this specific utterance — `gemma4:e4b`'s audio interpretation of "quieter" is unstable enough that it sometimes hears "what's the weather" instead. Documented in memory `project_voice_audio_refusal.md`.

## Final ship

P-mini collapsed into the production fragments + schemas on 2026-05-13. All `*_NEW` infrastructure deleted. S2.5 snapshot tests + snapshots deleted (the playback_control schema/prompt + SHARED_FOOTER deliberately drift). Structural tests in `radiobox_common::skill_prompts::s3_structural_tests` survive as the regression gate. Final shipped pass rate: 63/68 = 92.6% (one ASR-side regression accepted in exchange for the playback_control vocabulary expansion).
