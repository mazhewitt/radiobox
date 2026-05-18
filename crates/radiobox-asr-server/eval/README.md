# ASR eval corpus

Hand-graded production captures used by `src/bin/eval-asr.rs` to measure ASR
accuracy and latency in isolation.

## Layout

- `wavs/<date>/` — WAV captures from production, grouped by capture date.
  WAVs are committed (small, ~2.6 MB per ~40-clip capture day) so future
  model swaps can be regressed against the same audio without re-capturing.
- Manifests live alongside the change that introduced each capture set:
  - `openspec/changes/bump-asr-to-small-en/eval-manifest.toml` — 2026-05-18
    activations dump (37 entries, 2 TTS-loopback WAVs excluded).
  - Once that change archives, the manifest moves to
    `openspec/changes/archive/<date>-bump-asr-to-small-en/` and the WAVs
    stay here — the harness can still find them via `--manifest <archive-path>`.

The harness combines this corpus with `sounds/manifest.toml` (which has its
own ground-truth `transcript` field on each `[[entry]]`) for ≥ 100-call
latency measurement.

## Adding a new capture set

1. Drop WAVs under `eval/wavs/<YYYY-MM-DD>/`.
2. Write a sibling manifest with `[[entry]] file = "..." transcript = "..."`.
3. Reference the manifest with `--manifest <path>` when running `eval-asr`.
