#!/usr/bin/env python3
"""
Phase 0 spike for openspec/changes/archive/2026-05-09-voice-tiered-asr/.

Originally disposable. Kept post-archive because the change is parked, not
abandoned — the report references this script as the way to re-measure
Moonshine Medium on a fresh host before re-opening.

Loads `mlx-community/moonshine-medium-streaming-fp16` via the
`moonshine-voice` PyPI package (replaces the never-published
`useful-moonshine-mlx` referenced in the original proposal) and runs every
entry in `sounds/manifest.toml` through it. Produces:

  - per-utterance heard_text + closed-set WER + warm-inference latency
  - aggregates: closed-set WER, p50/p95 latency
  - Tiny-killer pass/fail flags: `Resume`, `Quieter`, `1Xtra`

Goal: decide whether Moonshine Medium MLX clears the gates from
`openspec/changes/voice-tiered-asr/tasks.md` §0 before we invest in
Phases 1–3 (rule matcher, in-process mlx-rs port, Mac-native orchestrator).

Gate criteria:
  - closed-set WER ≤ 5% (live-radio + playback-control entries)
  - Tiny-killer fixtures transcribe non-empty
  - p50 warm latency ≤ 200 ms for ≤ 4-second WAVs

Install (Apple Silicon Mac):

    # Recommended: one-shot via uv, no global env pollution.
    uv run --with moonshine-voice --python 3.12 -- \\
        python3 scripts/spike-moonshine-medium.py --runs 3 --verbose

    # Or install the package directly:
    uv pip install moonshine-voice
    # Weights download on first run; cache lives at ~/.cache/moonshine/.

Usage:

    ./scripts/spike-moonshine-medium.py
    ./scripts/spike-moonshine-medium.py --runs 3 --output results.json
    ./scripts/spike-moonshine-medium.py --limit 5 --verbose
"""
from __future__ import annotations

import argparse
import json
import statistics
import sys
import time
import tomllib
from dataclasses import asdict, dataclass, field
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
SOUNDS = REPO_ROOT / "sounds"
MANIFEST = SOUNDS / "manifest.toml"

# Model name on Hugging Face. The MLX loader resolves this to weights.
DEFAULT_MODEL_ID = "mlx-community/moonshine-medium-streaming-fp16"

# Fixtures used to verify the failure modes that killed the prior Tiny ONNX
# spike (openspec/changes/archive/2026-05-07-pi-asr-spike/report.md).
TINY_KILLERS = {
    "Resume": ["resume.wav"],
    "Quieter": ["quieter.wav"],
    "1Xtra":   ["play-1xtra.wav", "play-radio-1xtra.wav"],
}

# Tools whose entries count toward the closed-set WER gate. play_audio is
# excluded because the manifest's `transcript` is the ground-truth utterance,
# but programme names are open-vocabulary and are out of scope for the gate.
CLOSED_SET_TOOLS = {"play_live_radio", "playback_control", "now_playing"}


# ---------- WER (token-level Levenshtein) -----------------------------------

def normalise(s: str) -> list[str]:
    out = []
    for raw in s.lower().split():
        token = "".join(c for c in raw if c.isalnum())
        if token:
            out.append(token)
    return out


def wer(reference: str, hypothesis: str) -> tuple[float, int, int]:
    """Returns (wer, edits, ref_token_count). wer is edits/ref_tokens or 0 if ref empty."""
    ref = normalise(reference)
    hyp = normalise(hypothesis)
    n, m = len(ref), len(hyp)
    if n == 0:
        return (0.0 if m == 0 else 1.0, m, 0)
    # Standard edit-distance DP.
    prev = list(range(m + 1))
    for i in range(1, n + 1):
        curr = [i] + [0] * m
        for j in range(1, m + 1):
            if ref[i - 1] == hyp[j - 1]:
                curr[j] = prev[j - 1]
            else:
                curr[j] = 1 + min(prev[j - 1], prev[j], curr[j - 1])
        prev = curr
    edits = prev[m]
    return (edits / n, edits, n)


# ---------- Model loader ----------------------------------------------------

def load_model(model_id: str):
    """Load Moonshine Medium and return a callable `transcribe(wav_path) -> str`.

    Tries backends in order:

    1. ``moonshine_voice`` (current upstream PyPI package, on-device C bindings) —
       maps the ``mlx-community/moonshine-medium-streaming-fp16`` request to
       ``ModelArch.MEDIUM_STREAMING``. The mlx-community model is the same
       Medium-streaming architecture; only the runtime differs.
    2. Legacy ``useful_moonshine_mlx`` / ``moonshine_mlx`` / class-based API —
       kept for hypothetical historical installs.

    Install: ``uv pip install moonshine-voice``
    """
    # ---- Backend 1: moonshine_voice (current PyPI package) -----------------
    try:
        from moonshine_voice import Transcriber, ModelArch
        from moonshine_voice.download import get_model_for_language
        from moonshine_voice.utils import load_wav_file
    except ImportError:
        pass
    else:
        # The mlx-community/<...>-medium-streaming-fp16 model corresponds to
        # ModelArch.MEDIUM_STREAMING. Only English models are published, so
        # we hardcode 'en' rather than infer from model_id.
        model_path, model_arch = get_model_for_language(
            "en", ModelArch.MEDIUM_STREAMING
        )
        transcriber = Transcriber(model_path, model_arch)

        def _call(wav_path: Path) -> str:
            audio, sample_rate = load_wav_file(str(wav_path))
            transcript = transcriber.transcribe_without_streaming(
                audio, sample_rate=sample_rate
            )
            return " ".join(line.text for line in transcript.lines).strip()

        return _call

    # ---- Backend 2: legacy useful_moonshine_mlx (never published) ----------
    try:
        import useful_moonshine_mlx as moonshine_mlx
    except ImportError:
        try:
            import moonshine_mlx  # type: ignore
        except ImportError as exc:
            print(
                "ERROR: cannot import moonshine_voice or any legacy moonshine_mlx package.\n"
                "  Install: uv pip install moonshine-voice\n"
                "  Or:      uv run --with moonshine-voice scripts/spike-moonshine-medium.py ...",
                file=sys.stderr,
            )
            raise SystemExit(2) from exc
        else:
            mod = moonshine_mlx
    else:
        mod = moonshine_mlx

    transcribe_fn = getattr(mod, "transcribe", None)
    if callable(transcribe_fn):
        def _call(wav_path: Path) -> str:
            out = transcribe_fn(str(wav_path), model=model_id)
            if isinstance(out, dict):
                return out.get("text", "") or ""
            return str(out)
        return _call

    cls = getattr(mod, "Moonshine", None) or getattr(mod, "MoonshineMLX", None)
    if cls is not None and hasattr(cls, "from_pretrained"):
        instance = cls.from_pretrained(model_id)
        def _call(wav_path: Path) -> str:
            out = instance.transcribe(str(wav_path))
            if isinstance(out, dict):
                return out.get("text", "") or ""
            return str(out)
        return _call

    raise RuntimeError(
        f"Could not find a transcribe entry point on {mod.__name__}. "
        "Inspect the installed package and adapt load_model() accordingly."
    )


# ---------- Manifest loader -------------------------------------------------

@dataclass
class Entry:
    file: str
    tool: str
    transcript: str
    entity: str | None = None
    action: str | None = None
    expect_unresolved: bool = False


def load_manifest(path: Path) -> list[Entry]:
    data = tomllib.loads(path.read_text())
    out: list[Entry] = []
    for raw in data.get("entry", []):
        # Skip entries without a transcript (can't compute WER).
        if "transcript" not in raw or "tool" not in raw or "file" not in raw:
            continue
        out.append(
            Entry(
                file=raw["file"],
                tool=raw["tool"],
                transcript=raw["transcript"],
                entity=raw.get("entity"),
                action=raw.get("action"),
                expect_unresolved=bool(raw.get("expect_unresolved", False)),
            )
        )
    return out


# ---------- Per-entry result ------------------------------------------------

@dataclass
class Result:
    file: str
    tool: str
    transcript: str
    heard_text: str
    elapsed_ms_warm: list[float] = field(default_factory=list)
    elapsed_ms_median: float | None = None
    wer: float | None = None
    edits: int | None = None
    ref_tokens: int | None = None
    error: str | None = None


# ---------- Main ------------------------------------------------------------

def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--model", default=DEFAULT_MODEL_ID,
                        help=f"Model ID (default: {DEFAULT_MODEL_ID})")
    parser.add_argument("--runs", type=int, default=3,
                        help="Warm runs per WAV (after one warmup); reported elapsed is the median")
    parser.add_argument("--limit", type=int, default=0,
                        help="If >0, only run the first N entries (smoke test)")
    parser.add_argument("--output", type=Path, default=None,
                        help="Write per-entry JSON to this path (in addition to stdout summary)")
    parser.add_argument("--verbose", action="store_true",
                        help="Print one line per entry as it runs")
    args = parser.parse_args()

    if not MANIFEST.exists():
        print(f"ERROR: missing manifest {MANIFEST}", file=sys.stderr)
        return 2

    entries = load_manifest(MANIFEST)
    if args.limit:
        entries = entries[: args.limit]

    missing = [e.file for e in entries if not (SOUNDS / e.file).exists()]
    if missing:
        print(f"WARN: {len(missing)} manifest entries missing on disk; skipping: {missing}", file=sys.stderr)
        entries = [e for e in entries if (SOUNDS / e.file).exists()]

    print(f"# spike: moonshine-medium MLX")
    print(f"# model:    {args.model}")
    print(f"# entries:  {len(entries)} ({args.runs} warm runs each)")
    print(f"# manifest: {MANIFEST.relative_to(REPO_ROOT)}")
    print()

    print("loading model… (first call may download weights)")
    t0 = time.perf_counter()
    transcribe = load_model(args.model)
    # One untimed warmup against the first WAV to compile/cache the graph.
    if entries:
        try:
            _ = transcribe(SOUNDS / entries[0].file)
        except Exception as e:
            print(f"warmup FAILED: {e}", file=sys.stderr)
            return 3
    print(f"loaded + warmup: {(time.perf_counter() - t0):.2f}s")
    print()

    results: list[Result] = []
    for i, entry in enumerate(entries, 1):
        wav_path = SOUNDS / entry.file
        result = Result(
            file=entry.file,
            tool=entry.tool,
            transcript=entry.transcript,
            heard_text="",
        )

        last_text = ""
        try:
            for _ in range(args.runs):
                t = time.perf_counter()
                last_text = transcribe(wav_path)
                result.elapsed_ms_warm.append((time.perf_counter() - t) * 1000.0)
            result.heard_text = last_text
            result.elapsed_ms_median = statistics.median(result.elapsed_ms_warm)
            w, edits, ref_tokens = wer(entry.transcript, last_text)
            result.wer = w
            result.edits = edits
            result.ref_tokens = ref_tokens
        except Exception as e:
            result.error = f"{type(e).__name__}: {e}"

        results.append(result)

        if args.verbose or result.error:
            elapsed = f"{result.elapsed_ms_median:6.0f}" if result.elapsed_ms_median else "  ----"
            wer_str = f"{result.wer * 100:5.1f}%" if result.wer is not None else " ----"
            tag = "ERR " if result.error else ("OK  " if (result.wer or 1.0) <= 0.05 else "DIFF")
            print(f"  [{i:2d}/{len(entries)}] {tag} {elapsed} ms  WER {wer_str}  "
                  f"{entry.file:36s}  ref={entry.transcript!r}")
            if result.error:
                print(f"        error: {result.error}")
            elif result.heard_text.strip().lower() != entry.transcript.strip().lower():
                print(f"        heard: {result.heard_text!r}")

    # ---- Aggregates ----
    closed = [r for r in results if not r.error and r.tool in CLOSED_SET_TOOLS and r.ref_tokens]
    total_edits = sum(r.edits or 0 for r in closed)
    total_ref = sum(r.ref_tokens or 0 for r in closed)
    closed_set_wer = (total_edits / total_ref) if total_ref else float("nan")

    latencies = [
        ms for r in results if not r.error for ms in r.elapsed_ms_warm
    ]
    p50 = statistics.median(latencies) if latencies else None
    p95 = (sorted(latencies)[int(len(latencies) * 0.95)] if len(latencies) >= 20 else
           (max(latencies) if latencies else None))
    p_min = min(latencies) if latencies else None
    p_max = max(latencies) if latencies else None

    # Tiny-killer verdicts.
    killers: dict[str, dict] = {}
    by_file = {r.file: r for r in results}
    for label, files in TINY_KILLERS.items():
        files_present = [f for f in files if f in by_file]
        verdicts = [(f, by_file[f]) for f in files_present]
        if not verdicts:
            killers[label] = {"present": False}
            continue
        killers[label] = {
            "present": True,
            "files": [
                {
                    "file": f,
                    "heard": r.heard_text,
                    "wer": r.wer,
                    "non_empty": bool(r.heard_text.strip()),
                }
                for f, r in verdicts
            ],
            "all_non_empty": all(bool(r.heard_text.strip()) for _, r in verdicts),
        }

    print()
    print("## summary")
    print(f"entries:               {len(results)}")
    print(f"errors:                {sum(1 for r in results if r.error)}")
    print(f"closed-set WER:        {closed_set_wer * 100:.2f}%  ({total_edits} edits / {total_ref} ref tokens)  "
          f"[gate: ≤ 5.00%  →  {'PASS' if closed_set_wer <= 0.05 else 'FAIL'}]")
    if p50 is not None:
        print(f"latency (warm, all):   min {p_min:.0f}  p50 {p50:.0f}  p95 {p95:.0f}  max {p_max:.0f}  ms  (n={len(latencies)})")
        print(f"latency gate:          p50 ≤ 200 ms  →  {'PASS' if p50 <= 200 else 'FAIL'}")
    print()
    print("## tiny-killer verdicts")
    for label, info in killers.items():
        if not info.get("present"):
            print(f"  {label:8s}  SKIP   (no fixture in corpus)")
            continue
        verdict = "PASS" if info["all_non_empty"] else "FAIL"
        print(f"  {label:8s}  {verdict}")
        for f in info["files"]:
            print(f"            {f['file']:32s}  heard={f['heard']!r}")

    # ---- JSON output ----
    if args.output:
        payload = {
            "model": args.model,
            "manifest": str(MANIFEST.relative_to(REPO_ROOT)),
            "entries": [asdict(r) for r in results],
            "aggregates": {
                "closed_set_wer": closed_set_wer,
                "closed_set_edits": total_edits,
                "closed_set_ref_tokens": total_ref,
                "latency_ms": {
                    "min": p_min, "p50": p50, "p95": p95, "max": p_max,
                    "n": len(latencies),
                },
                "errors": sum(1 for r in results if r.error),
            },
            "tiny_killers": killers,
            "gates": {
                "closed_set_wer_5pct": closed_set_wer <= 0.05,
                "p50_latency_200ms":   (p50 or 9e9) <= 200,
                "tiny_killers_pass":   all(
                    (info.get("all_non_empty", False)) for info in killers.values() if info.get("present")
                ),
            },
        }
        args.output.write_text(json.dumps(payload, indent=2, default=str))
        print(f"\nwrote: {args.output}")

    # Exit non-zero if any gate fails (so CI / scripts can branch on it).
    gates = [
        closed_set_wer <= 0.05,
        (p50 or 9e9) <= 200,
        all(info.get("all_non_empty", False) for info in killers.values() if info.get("present")),
    ]
    return 0 if all(gates) else 1


if __name__ == "__main__":
    raise SystemExit(main())
