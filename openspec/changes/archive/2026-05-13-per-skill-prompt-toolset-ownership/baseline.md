# Pre-S2.5 baselines (captured 2026-05-13)

## Prompt + tool list

Captured from `main` at commit `7afc696` (just before the per-skill refactor):

- `crates/radiobox-orchestrator/src/skills/snapshots/system_prompt_pre_s25.txt` — 6017 bytes; verbatim runtime value of `radiobox_voice::SYSTEM_PROMPT`.
- `crates/radiobox-orchestrator/src/skills/snapshots/tool_definitions_pre_s25.json` — 14 tool schemas, sorted by tool name, pretty-printed.

Captured via a one-shot `dump_baseline` binary in `radiobox-voice` (deleted after the snapshots landed). The orchestrator's `assembly_snapshot_tests` module compares the post-S2.5 assembled output against these files on every test run.

## Eval corpus

```
$ cargo test --release -p radiobox-voice --test eval_corpus corpus_passes -- --ignored --nocapture
=== Voice eval report ===
Total: 68, Passed: 58 (85.3%)
Per tool:
  extend_timer         1/1 (100.0%)
  now_playing          3/3 (100.0%)
  pause_timer          0/1 (0.0%)
  play_audio           8/14 (57.1%)
  play_live_radio      21/22 (95.5%)
  playback_control     9/11 (81.8%)
  query_timer          2/2 (100.0%)
  resume_timer         1/1 (100.0%)
  search_bbc_sounds    2/2 (100.0%)
  start_timer          2/2 (100.0%)
  stop_everything      1/1 (100.0%)
  weather_query        8/8 (100.0%)
```

Notes:
- 3 of the 10 failures are missing-WAV errors (`play-the-food-chain.wav`, `play-the-kitchen-cabinet.wav`, `play-the-food-program.wav` — not present in `sounds/`); they are not S2.5-related.
- Effective pre-S2.5 baseline therefore = **58/65 = 89.2%** on present recordings.
- Run against laptop-local Ollama at `127.0.0.1:11434`, model `gemma4:e4b`, on a warmed model. Total run time: ~120s.

## Post-S2.5 result

```
$ cargo test --release -p radiobox-voice --test eval_corpus corpus_passes -- --ignored --nocapture
=== Voice eval report ===
Total: 68, Passed: 61 (89.7%)
Per tool:
  extend_timer         1/1 (100.0%)
  now_playing          3/3 (100.0%)
  pause_timer          1/1 (100.0%)      ← was 0/1 pre-S2.5
  play_audio           9/14 (64.3%)      ← was 8/14 pre-S2.5
  play_live_radio      21/22 (95.5%)
  playback_control     10/11 (90.9%)     ← was 9/11 pre-S2.5
  query_timer          2/2 (100.0%)
  resume_timer         1/1 (100.0%)
  search_bbc_sounds    2/2 (100.0%)
  start_timer          2/2 (100.0%)
  stop_everything      1/1 (100.0%)
  weather_query        8/8 (100.0%)
```

**Delta:** +3 passing tests (58→61), zero regressions. The 3 newly-passing utterances flipped from fail to pass under the new per-skill grouping; the same 3 missing-WAV errors persist (unchanged). Within run-to-run variance for an LLM eval, this is a no-regression result with a small upside — exactly what a behaviour-neutral structural refactor should look like.
