# Spike scripts

Ad-hoc measurement scripts. **Not part of CI.** Each script targets a single
question, runs once or twice, and is kept around because the harness is useful
for the next time the question comes up.

| script | spike change | purpose |
|---|---|---|
| `run-moonshine-spike.py` | `moonshine-asr-spike` (2026-05-10) | Measure latency + WER of Moonshine ONNX models against `sounds/manifest.toml`. Output: `/tmp/radiobox-baseline/moonshine-spike.md`. Generalises to any HF model name passed via `--model`. |

## Running

These scripts assume an out-of-tree venv (e.g. `~/radiobox-asr-spike/.venv`) so
their fat ML dependencies (onnxruntime, librosa, jiwer, numba, …) don't pollute
the project's main env. See each script's docstring for the install line.

When a candidate model fails the spike, the result lives in a follow-up memory
(see `project_followup_asr_pivot.md`), not in the repo — the script is the
reproducible artifact, the verdict is captured separately.
