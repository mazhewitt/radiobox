#!/usr/bin/env python3
"""Moonshine-tiny / -base spike: measure latency + WER on the Radiobox voice corpus.

Reads /Users/mazdahewitt/projects/Radiobox/sounds/manifest.toml, transcribes each
WAV with Moonshine ONNX, computes per-file WER vs the ground-truth `transcript`
field, and writes a markdown report to /tmp/radiobox-baseline/moonshine-spike.md.

Usage:
    python3 run-spike.py [--model moonshine/tiny|moonshine/base] [--limit N]
                         [--append] [--label "Mac Studio M1 Max"]
"""
from __future__ import annotations

import argparse
import hashlib
import platform
import re
import statistics
import string
import subprocess
import sys
import time
from pathlib import Path

import jiwer
import librosa
import numpy as np
import onnxruntime as ort
import tomli

import moonshine_onnx as mo

# Force CoreML provider before MoonshineOnnxModel constructs its sessions.
# The library calls onnxruntime.InferenceSession(path) with no providers kwarg,
# so we monkey-patch to inject CoreML + CPU as fallback.
_ORIG_INFERENCE_SESSION = ort.InferenceSession


def _patched_session(path_or_bytes, *args, **kwargs):
    if "providers" not in kwargs:
        kwargs["providers"] = ["CoreMLExecutionProvider", "CPUExecutionProvider"]
    return _ORIG_INFERENCE_SESSION(path_or_bytes, *args, **kwargs)


ort.InferenceSession = _patched_session

REPO_SOUNDS = Path("/Users/mazdahewitt/projects/Radiobox/sounds")
MANIFEST = REPO_SOUNDS / "manifest.toml"
REPORT_DIR = Path("/tmp/radiobox-baseline")
REPORT = REPORT_DIR / "moonshine-spike.md"

# Decision thresholds (laptop, see design.md D2/D6)
LAPTOP_P50_MS = 80.0   # primary
LAPTOP_P50_STRETCH_MS = 60.0
WER_PRIMARY = 0.10
WER_STRETCH = 0.05
HW_FACTOR = 1.25  # M4 Pro laptop -> M1 Max Studio

WER_TRANSFORM = jiwer.Compose([
    jiwer.ToLowerCase(),
    jiwer.RemovePunctuation(),
    jiwer.RemoveMultipleSpaces(),
    jiwer.Strip(),
    jiwer.ReduceToListOfListOfWords(),
])


# ---- regex pre-parser (closed-set commands) -----------------------------------

# Maps Moonshine output -> (tool, optional entity, optional action). Returns None
# if no rule matches (which is expected for free-text searches and unknown phrases).
WORD_TO_DIGIT = {
    "one": "1", "two": "2", "three": "3", "four": "4", "five": "5",
    "six": "6", "seven": "7", "eight": "8", "nine": "9",
}
LIVE_STATIONS = {
    "1": "bbc_radio_one", "one": "bbc_radio_one",
    "2": "bbc_radio_two", "two": "bbc_radio_two",
    "3": "bbc_radio_three", "three": "bbc_radio_three",
    "4": "bbc_radio_fourfm", "four": "bbc_radio_fourfm",
    "4 extra": "bbc_radio_four_extra", "four extra": "bbc_radio_four_extra",
    "5 live": "bbc_radio_five_live", "five live": "bbc_radio_five_live",
    "6 music": "bbc_6music", "six music": "bbc_6music",
    "1xtra": "bbc_1xtra", "one xtra": "bbc_1xtra",
    "world service": "bbc_world_service",
    "asian network": "bbc_asian_network",
}


def _normalise(text: str) -> str:
    t = text.lower().strip()
    t = re.sub(r"[^a-z0-9 ]+", " ", t)
    t = re.sub(r"\s+", " ", t).strip()
    # strip wake prefix
    t = re.sub(r"^(hey jarvis|jarvis)\s+", "", t)
    # strip filler
    t = re.sub(r"^(could you|can you|please)\s+", "", t)
    t = re.sub(r"^(put on|stick on|switch (?:on |to )?|turn on)\s+", "play ", t)
    return t


def regex_route(text: str):
    n = _normalise(text)
    # playback control
    if re.fullmatch(r"stop|pause|resume|next|skip", n):
        return ("playback_control", None, n if n != "skip" else "next")
    if re.fullmatch(r"louder|turn it up", n):
        return ("playback_control", None, "volume_up")
    if re.fullmatch(r"quieter|turn it down", n):
        return ("playback_control", None, "volume_down")
    if "stop everything" in n or "shut up" in n:
        return ("stop_everything", None, None)
    # live radio: "play (the )? <station>"
    m = re.match(r"^play(?: the| on)?\s+(?:radio\s+)?(.+)$", n)
    if m:
        rest = m.group(1).strip()
        rest = re.sub(r"^radio\s+", "", rest)
        if rest in LIVE_STATIONS:
            return ("play_live_radio", LIVE_STATIONS[rest], None)
        # try first token (e.g. "play radio 4 please")
        first = rest.split()[0] if rest else ""
        first2 = " ".join(rest.split()[:2]) if rest else ""
        if first2 in LIVE_STATIONS:
            return ("play_live_radio", LIVE_STATIONS[first2], None)
        if first in LIVE_STATIONS:
            return ("play_live_radio", LIVE_STATIONS[first], None)
    return None


# ---- audio + inference --------------------------------------------------------

def load_wav(path: Path) -> np.ndarray:
    audio, sr = librosa.load(str(path), sr=16000, mono=True)
    return audio.astype(np.float32)


def transcribe_audio(model, audio: np.ndarray) -> str:
    # MoonshineOnnxModel.generate expects shape (1, samples) float32
    a = audio[np.newaxis, :]
    tokens = model.generate(a)
    text = mo.load_tokenizer().decode_batch(tokens)
    return text[0] if text else ""


def time_call(fn) -> tuple[float, object]:
    t0 = time.perf_counter()
    out = fn()
    return ((time.perf_counter() - t0) * 1000.0, out)


# ---- WER ----------------------------------------------------------------------

# Word-form ↔ digit-form normalization. The downstream regex pre-parser already
# treats "Radio 4" and "Radio four" as equivalent, so the WER metric should too —
# otherwise we measure formatting noise rather than transcription accuracy.
_WORD_TO_DIGIT_WER = {
    "zero": "0", "one": "1", "two": "2", "three": "3", "four": "4",
    "five": "5", "six": "6", "seven": "7", "eight": "8", "nine": "9", "ten": "10",
}


def normalise_for_wer(text: str) -> str:
    t = text.lower().strip()
    t = t.translate(str.maketrans("", "", string.punctuation))
    t = re.sub(r"\s+", " ", t).strip()
    # word→digit so "one" and "1" compare equal
    tokens = [_WORD_TO_DIGIT_WER.get(tok, tok) for tok in t.split()]
    return " ".join(tokens)


def file_wer(reference: str, hypothesis: str) -> float:
    ref = normalise_for_wer(reference)
    hyp = normalise_for_wer(hypothesis)
    if not ref:
        return 0.0 if not hyp else 1.0
    return jiwer.wer(ref, hyp)


# ---- main loop ----------------------------------------------------------------

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--model", default="moonshine/tiny")
    ap.add_argument("--limit", type=int, default=0, help="0 = all entries")
    ap.add_argument("--append", action="store_true",
                    help="append to existing report instead of overwriting")
    ap.add_argument("--label", default="laptop (M4 Pro)",
                    help="hardware label for the report header")
    args = ap.parse_args()

    REPORT_DIR.mkdir(parents=True, exist_ok=True)

    print(f"[spike] model={args.model} label={args.label}")
    print(f"[spike] loading manifest {MANIFEST}")
    with MANIFEST.open("rb") as f:
        manifest = tomli.load(f)
    entries = manifest["entry"]
    if args.limit:
        entries = entries[: args.limit]
    print(f"[spike] {len(entries)} entries")

    # Time process cold-start: model load + first inference
    print(f"[spike] loading model {args.model} (CoreML provider)")
    t0 = time.perf_counter()
    model = mo.MoonshineOnnxModel(model_name=args.model)
    model_load_ms = (time.perf_counter() - t0) * 1000.0
    print(f"[spike] model load: {model_load_ms:.0f} ms")

    # find active execution provider (best effort: check encoder session)
    providers = []
    encoder_path = None
    for sess_attr in ("encoder", "decoder"):
        sess = getattr(model, sess_attr, None)
        if sess is not None and hasattr(sess, "get_providers"):
            providers = sess.get_providers()
            try:
                encoder_path = sess._model_path  # private but useful
            except AttributeError:
                pass
            break
    print(f"[spike] active providers: {providers}")

    encoder_sha = "?"
    if encoder_path and Path(encoder_path).exists():
        with open(encoder_path, "rb") as f:
            encoder_sha = hashlib.sha256(f.read()).hexdigest()[:16]

    # Process cold (first inference of any kind)
    rows = []
    process_cold_ms = None
    warm_all_ms: list[float] = []
    misroutes = []

    for i, entry in enumerate(entries):
        wav_path = REPO_SOUNDS / entry["file"]
        if not wav_path.exists():
            print(f"[spike] WARN missing {wav_path}, skipping")
            continue
        audio = load_wav(wav_path)
        # 1 cold run (per file) + 5 warm runs
        timings: list[float] = []
        hyp = ""
        for k in range(6):
            ms, out = time_call(lambda: transcribe_audio(model, audio))
            if process_cold_ms is None:
                process_cold_ms = ms
            timings.append(ms)
            hyp = out
        cold_ms = timings[0]
        warm_runs = timings[1:]
        warm_p50 = statistics.median(warm_runs)
        warm_all_ms.extend(warm_runs)

        ref = entry.get("transcript", "")
        wer = file_wer(ref, hyp) if ref else None

        # regex route check (only for closed-set tools)
        expected_tool = entry.get("tool")
        expected_action = entry.get("action")
        expected_entity = entry.get("entity")
        routed = regex_route(hyp)
        # only mark misroute for closed-set commands that the regex *should* handle
        closed_set = expected_tool in {"play_live_radio", "playback_control", "stop_everything"}
        if closed_set:
            ok = (routed is not None
                  and routed[0] == expected_tool
                  and (expected_action is None or routed[2] == expected_action)
                  and (expected_entity is None or routed[1] == expected_entity))
        else:
            ok = True  # not in scope of regex pre-parser

        if not ok:
            misroutes.append({
                "file": entry["file"],
                "ref": ref, "hyp": hyp,
                "expected": (expected_tool, expected_entity, expected_action),
                "routed": routed,
            })

        rows.append({
            "file": entry["file"],
            "ref": ref,
            "hyp": hyp,
            "wer": wer,
            "cold_ms": cold_ms,
            "warm_p50_ms": warm_p50,
            "regex_ok": ok,
            "closed_set": closed_set,
            "tool": expected_tool,
        })
        marker = "✓" if (wer is not None and wer < 0.10 and ok) else "✗"
        wer_str = f"{wer*100:5.1f}%" if wer is not None else "  n/a"
        print(f"  [{i+1:3d}/{len(entries)}] {marker} {entry['file']:42s} "
              f"warm_p50={warm_p50:6.1f}ms wer={wer_str}")

    # ---- aggregate ----------------------------------------------------------
    # corpus-level WER (jiwer over all refs/hyps)
    refs_all = [normalise_for_wer(r["ref"]) for r in rows if r["ref"]]
    hyps_all = [normalise_for_wer(r["hyp"]) for r in rows if r["ref"]]
    agg_wer = jiwer.wer(refs_all, hyps_all) if refs_all else 0.0

    warm_all_ms_sorted = sorted(warm_all_ms)
    p50 = statistics.median(warm_all_ms_sorted)
    p95 = warm_all_ms_sorted[int(len(warm_all_ms_sorted) * 0.95) - 1] if warm_all_ms_sorted else 0.0
    studio_p50 = p50 * HW_FACTOR

    # ---- recommendation -----------------------------------------------------
    misroute_count = len(misroutes)
    latency_pass = studio_p50 < 100.0
    wer_pass = agg_wer < WER_PRIMARY
    regex_pass = misroute_count == 0
    if latency_pass and wer_pass and regex_pass:
        rec = "**Build Story A**"
        rationale = (
            f"All criteria met: warm p50 {p50:.1f} ms (laptop) → ~{studio_p50:.1f} ms "
            f"on Mac Studio (×{HW_FACTOR} factor) is under the 100 ms budget; "
            f"aggregate WER {agg_wer*100:.2f}% is under 10%; "
            f"closed-set regex pre-parser had zero misroutes across "
            f"{sum(1 for r in rows if r['closed_set'])} closed-set utterances. "
            f"Proceed to write the `moonshine-asr-server` proposal using "
            f"`{args.model}`."
        )
    elif (not wer_pass) and latency_pass:
        rec = "**Pivot to whisper-MLX small.en**"
        rationale = (
            f"Latency is fine (p50 {p50:.1f} ms laptop → ~{studio_p50:.1f} ms Studio) "
            f"but WER {agg_wer*100:.2f}% > 10%. Per design D6, do NOT step up to "
            f"moonshine/base — accuracy gains are likely small; pivot model family."
        )
    elif (not latency_pass) and wer_pass:
        rec = "**Pivot to moonshine/base**"
        rationale = (
            f"WER {agg_wer*100:.2f}% is acceptable but latency p50 "
            f"{p50:.1f} ms laptop → ~{studio_p50:.1f} ms Studio exceeds the 100 ms "
            f"budget. Try moonshine/base; if base is also too slow, fall back to "
            f"whisper-MLX small.en."
        )
    elif not regex_pass and wer_pass and latency_pass:
        rec = "**Story A blocked: regex misroutes despite low aggregate WER**"
        rationale = (
            f"Headline numbers (WER {agg_wer*100:.2f}%, p50 {p50:.1f} ms) look "
            f"green but {misroute_count} closed-set utterance(s) misroute. See the "
            f"per-utterance failure analysis; the smallest possible regex "
            f"hardening should be tried before pivoting models."
        )
    else:
        rec = "**Pivot to whisper-MLX small.en**"
        rationale = (
            f"Both latency ({p50:.1f} ms laptop / ~{studio_p50:.1f} ms Studio) "
            f"and WER ({agg_wer*100:.2f}%) miss the bar. Try whisper-MLX small.en; "
            f"if that fails, candle-metal whisper-small.en is the safe baseline."
        )

    # ---- failure analysis ---------------------------------------------------
    failures = []
    for r in rows:
        flagged = []
        if r["wer"] is not None and r["wer"] > 0.25:
            flagged.append(f"WER {r['wer']*100:.0f}%")
        if not r["regex_ok"]:
            flagged.append("regex misroute")
        if flagged:
            failures.append((r, flagged))

    # ---- markdown report ---------------------------------------------------
    sysctl_out = ""
    try:
        sysctl_out = subprocess.check_output(
            ["sysctl", "-n", "machdep.cpu.brand_string", "hw.model"],
            text=True, timeout=2,
        ).strip().replace("\n", " / ")
    except Exception:
        sysctl_out = "unknown"

    lines = []
    if not args.append or not REPORT.exists():
        lines.append("# Moonshine ASR spike — Radiobox voice corpus\n")
    lines.append(f"## Run: {args.model}  ({args.label})\n")
    lines.append(f"- Date: {time.strftime('%Y-%m-%d %H:%M:%S %Z')}")
    lines.append(f"- Hardware: {args.label} — {sysctl_out}")
    lines.append(f"- Python: {sys.version.split()[0]}")
    lines.append(f"- ONNX Runtime: {ort.__version__}")
    lines.append(f"- Active providers: {providers}")
    mo_version = getattr(mo, "version", None)
    if hasattr(mo_version, "__file__"):
        # `version` is a module — read its file for the embedded version string
        try:
            mo_version = (Path(mo_version.__file__).read_text()
                          .strip().splitlines()[-1])
        except Exception:
            mo_version = "(module)"
    lines.append(f"- moonshine_onnx version: {mo_version}")
    lines.append(f"- Model: `{args.model}` (encoder sha256[0:16] = `{encoder_sha}`)")
    lines.append(f"- Corpus: {len(rows)} files (manifest: `{MANIFEST}`)")
    lines.append(f"- Note on corpus size: original spike spec said 54; manifest now has {len(manifest['entry'])} entries (it grew between proposal and execution).")
    lines.append("")
    lines.append("### Summary")
    lines.append("")
    lines.append("| metric | value | threshold |")
    lines.append("|---|---|---|")
    lines.append(f"| process cold (model load + first inference) | {process_cold_ms:.0f} ms | — |")
    lines.append(f"| warm p50 (laptop) | **{p50:.1f} ms** | < {LAPTOP_P50_MS:.0f} ms (stretch < {LAPTOP_P50_STRETCH_MS:.0f}) |")
    lines.append(f"| warm p95 (laptop) | {p95:.1f} ms | — |")
    lines.append(f"| warm p50 (Mac Studio extrapolation, ×{HW_FACTOR}) | **{studio_p50:.1f} ms** | < 100 ms |")
    lines.append(f"| aggregate WER | **{agg_wer*100:.2f}%** | < {WER_PRIMARY*100:.0f}% (stretch < {WER_STRETCH*100:.0f}%) |")
    lines.append(f"| regex misroutes (closed-set) | **{misroute_count}** | 0 |")
    lines.append(f"| closed-set utterances tested | {sum(1 for r in rows if r['closed_set'])} | — |")
    lines.append("")
    lines.append("### Recommendation")
    lines.append("")
    lines.append(rec)
    lines.append("")
    lines.append(rationale)
    lines.append("")

    if failures:
        lines.append("### Per-utterance failure analysis")
        lines.append("")
        lines.append("| file | ref | hyp | flags | hypothesis |")
        lines.append("|---|---|---|---|---|")
        for r, flags in failures:
            hypth = []
            if any(p in r["ref"].lower() for p in ("asian network", "1xtra", "world service", "5 live")):
                hypth.append("proper noun / station name")
            if r["wer"] is not None and r["wer"] > 0.5:
                hypth.append("possible misheard core verb")
            if not r["regex_ok"] and r["wer"] is not None and r["wer"] < 0.1:
                hypth.append("transcript fine, regex pattern gap")
            ref = r["ref"].replace("|", "\\|")
            hyp = r["hyp"].replace("|", "\\|")
            lines.append(f"| `{r['file']}` | {ref} | {hyp} | {', '.join(flags)} | {'; '.join(hypth) or '—'} |")
        lines.append("")

    if misroutes:
        lines.append("### Regex misroutes (closed-set commands)")
        lines.append("")
        for m in misroutes:
            lines.append(f"- `{m['file']}` — ref=`{m['ref']}` hyp=`{m['hyp']}` "
                         f"expected={m['expected']} routed={m['routed']}")
        lines.append("")

    lines.append("### Per-file table")
    lines.append("")
    lines.append("| file | ref | hyp | WER | cold_ms | warm_p50_ms | regex_ok |")
    lines.append("|---|---|---|---|---|---|---|")
    for r in rows:
        wer_s = f"{r['wer']*100:.1f}%" if r["wer"] is not None else "n/a"
        ref = r["ref"].replace("|", "\\|")
        hyp = r["hyp"].replace("|", "\\|")
        ok = "✓" if r["regex_ok"] else "✗"
        if not r["closed_set"]:
            ok = "—"
        lines.append(f"| `{r['file']}` | {ref} | {hyp} | {wer_s} | "
                     f"{r['cold_ms']:.0f} | {r['warm_p50_ms']:.0f} | {ok} |")
    lines.append("")

    text = "\n".join(lines) + "\n"
    mode = "a" if args.append else "w"
    with REPORT.open(mode) as f:
        f.write(text)
    print(f"\n[spike] report written to {REPORT}")
    print(f"[spike] recommendation: {rec}")


if __name__ == "__main__":
    main()
