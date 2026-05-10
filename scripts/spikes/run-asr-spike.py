#!/usr/bin/env python3
"""ASR spike harness: measure latency + WER on the Radiobox voice corpus.

Backend-agnostic version of the original Moonshine spike. Supports:
    --backend moonshine     (useful-moonshine-onnx + ONNX Runtime + CoreML EP)
    --backend whisper-mlx   (mlx-whisper from Apple, runs on Metal)
    --backend sensevoice    (FunAudioLLM SenseVoice-Small via funasr + PyTorch MPS)

Reads /Users/mazdahewitt/projects/Radiobox/sounds/manifest.toml, transcribes
each WAV, computes per-file WER vs the ground-truth `transcript` field, runs
the closed-set regex pre-parser, and writes a markdown report to
/tmp/radiobox-baseline/moonshine-spike.md.

Usage examples:
    python3 run-asr-spike.py --backend moonshine --model moonshine/tiny
    python3 run-asr-spike.py --backend whisper-mlx \
        --model mlx-community/whisper-small.en-mlx --append

Install (in an out-of-tree venv, see scripts/spikes/README.md):
    pip install useful-moonshine-onnx mlx-whisper librosa jiwer tomli
"""
from __future__ import annotations

import os
# Apple's networking globals (`nw_settings`, `_os_log_preferences_refresh`) aren't
# fork-safe. PyTorch/MPS spawns worker threads during model load, and *anything*
# that subsequently calls fork() — modelscope's downloader, our subprocess.run,
# multiprocessing — can SIGSEGV in the child during pre-exec init. Setting this
# before imports tells Apple's runtime to skip the fork-safety check.
os.environ.setdefault("OBJC_DISABLE_INITIALIZE_FORK_SAFETY", "YES")

import argparse
import hashlib
import platform
import re
import statistics
import string
import sys
import time
from pathlib import Path

import jiwer
import librosa
import numpy as np
import tomli

REPO_SOUNDS = Path("/Users/mazdahewitt/projects/Radiobox/sounds")
MANIFEST = REPO_SOUNDS / "manifest.toml"
REPORT_DIR = Path("/tmp/radiobox-baseline")
REPORT = REPORT_DIR / "moonshine-spike.md"

# Decision thresholds (laptop, see openspec/changes/moonshine-asr-spike/design.md D2/D6)
LAPTOP_P50_MS = 80.0
LAPTOP_P50_STRETCH_MS = 60.0
WER_PRIMARY = 0.10
WER_STRETCH = 0.05
HW_FACTOR = 1.25  # M4 Pro laptop -> M1 Max Studio


# ---- backend abstraction -----------------------------------------------------

class Backend:
    name: str = "?"
    runtime_label: str = "?"

    def load(self, model_name: str) -> float:
        """Load the model. Returns wall-clock load time in ms."""
        raise NotImplementedError

    def transcribe(self, audio: np.ndarray) -> str:
        raise NotImplementedError

    def fingerprint(self) -> dict:
        """Return runtime/model identifying info for the report header."""
        return {}


class MoonshineBackend(Backend):
    name = "moonshine"

    def __init__(self):
        import onnxruntime as ort
        # Force CoreML provider before MoonshineOnnxModel constructs sessions —
        # the library calls InferenceSession(path) without providers=, defaulting to CPU.
        _orig = ort.InferenceSession

        def _patched(path_or_bytes, *args, **kwargs):
            if "providers" not in kwargs:
                kwargs["providers"] = ["CoreMLExecutionProvider", "CPUExecutionProvider"]
            return _orig(path_or_bytes, *args, **kwargs)

        ort.InferenceSession = _patched
        import moonshine_onnx as mo
        self.ort = ort
        self.mo = mo
        self.model = None
        self.providers: list[str] = []
        self.encoder_sha = "?"
        self.runtime_label = f"ONNX Runtime {ort.__version__}"

    def load(self, model_name: str) -> float:
        t0 = time.perf_counter()
        self.model = self.mo.MoonshineOnnxModel(model_name=model_name)
        load_ms = (time.perf_counter() - t0) * 1000.0
        # discover providers + encoder sha (best-effort)
        sess = getattr(self.model, "encoder", None)
        if sess is not None and hasattr(sess, "get_providers"):
            self.providers = sess.get_providers()
            try:
                p = sess._model_path
                if p and Path(p).exists():
                    self.encoder_sha = hashlib.sha256(
                        Path(p).read_bytes()).hexdigest()[:16]
            except AttributeError:
                pass
        return load_ms

    def transcribe(self, audio: np.ndarray) -> str:
        a = audio[np.newaxis, :].astype(np.float32)
        tokens = self.model.generate(a)
        text = self.mo.load_tokenizer().decode_batch(tokens)
        return text[0] if text else ""

    def fingerprint(self) -> dict:
        v = getattr(self.mo, "version", None)
        if hasattr(v, "__file__"):
            try:
                v = (Path(v.__file__).read_text().strip().splitlines()[-1])
            except Exception:
                v = "(module)"
        return {
            "runtime": self.runtime_label,
            "providers": str(self.providers),
            "lib_version": f"moonshine_onnx {v}",
            "model_sha16": self.encoder_sha,
        }


class WhisperMlxBackend(Backend):
    name = "whisper-mlx"

    def __init__(self):
        import mlx
        import mlx_whisper
        from mlx_whisper import load_models
        self.mlx = mlx
        self.mlx_whisper = mlx_whisper
        self.load_models = load_models
        self.repo: str | None = None
        self._weights_sha = "?"
        self.runtime_label = f"mlx {getattr(mlx, '__version__', '?')} / mlx-whisper {mlx_whisper.__version__ if hasattr(mlx_whisper,'__version__') else '?'}"

    def load(self, model_name: str) -> float:
        # mlx_whisper.transcribe loads on first call and caches via lru_cache on
        # load_models.load_model. We trigger that here to get a clean load timing.
        self.repo = model_name
        t0 = time.perf_counter()
        # Force model load via load_models. Returns an instance, but we don't
        # actually need to keep it — transcribe() will hit the lru cache.
        self._model = self.load_models.load_model(model_name)
        load_ms = (time.perf_counter() - t0) * 1000.0
        # weight checksum: weights.npz inside the cached HF snapshot
        try:
            from huggingface_hub import snapshot_download
            local = Path(snapshot_download(model_name))
            wfile = local / "weights.npz"
            if wfile.exists():
                self._weights_sha = hashlib.sha256(
                    wfile.read_bytes()).hexdigest()[:16]
        except Exception:
            pass
        return load_ms

    def transcribe(self, audio: np.ndarray) -> str:
        out = self.mlx_whisper.transcribe(
            audio.astype(np.float32),
            path_or_hf_repo=self.repo,
            verbose=None,
            # `temperature=(0.0,)` skips fallback retries — we want a single,
            # deterministic shot per call so timings are comparable.
            temperature=(0.0,),
            condition_on_previous_text=False,
        )
        return (out.get("text") or "").strip()

    def fingerprint(self) -> dict:
        return {
            "runtime": self.runtime_label,
            "providers": "Metal (MLX)",
            "lib_version": "",
            "model_sha16": self._weights_sha,
        }


class SenseVoiceBackend(Backend):
    name = "sensevoice"
    # SenseVoice's autoregressive output is wrapped in special tokens:
    # `<|en|><|EMO_UNKNOWN|><|Speech|><|withitn|>actual text`
    _TAG_RE = re.compile(r"<\|[^|]+\|>")

    def __init__(self):
        import torch
        from funasr import AutoModel
        self.torch = torch
        self.AutoModel = AutoModel
        self.model = None
        self.repo: str | None = None
        self.device = "mps" if torch.backends.mps.is_available() else "cpu"
        self.runtime_label = f"funasr / torch {torch.__version__} / device={self.device}"

    def load(self, model_name: str) -> float:
        self.repo = model_name
        t0 = time.perf_counter()
        self.model = self.AutoModel(
            model=model_name,
            device=self.device,
            disable_update=True,
            disable_log=True,
            disable_pbar=True,
            trust_remote_code=False,
        )
        return (time.perf_counter() - t0) * 1000.0

    def transcribe(self, audio: np.ndarray) -> str:
        res = self.model.generate(
            input=audio.astype(np.float32),
            language="en",
            use_itn=True,
            batch_size_s=60,
        )
        if not res:
            return ""
        raw = res[0].get("text") or ""
        return self._TAG_RE.sub("", raw).strip()

    def fingerprint(self) -> dict:
        # Don't call modelscope.snapshot_download here — it forks for git
        # verification, and PyTorch+MPS leaves threads alive that make Apple's
        # post-fork networking handlers SIGSEGV. Read the cached file directly
        # from the standard modelscope cache location instead.
        sha = "?"
        try:
            cache = Path.home() / ".cache" / "modelscope" / "hub" / "models" / self.repo / "model.pt"
            if cache.exists():
                sha = hashlib.sha256(cache.read_bytes()).hexdigest()[:16]
        except Exception:
            pass
        return {
            "runtime": self.runtime_label,
            "providers": f"PyTorch {self.device.upper()}",
            "lib_version": "",
            "model_sha16": sha,
        }


def make_backend(name: str) -> Backend:
    if name == "moonshine":
        return MoonshineBackend()
    if name == "whisper-mlx":
        return WhisperMlxBackend()
    if name == "sensevoice":
        return SenseVoiceBackend()
    raise SystemExit(f"unknown backend: {name}")


# ---- regex pre-parser (closed-set commands) ----------------------------------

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
    t = re.sub(r"^(hey jarvis|jarvis)\s+", "", t)
    t = re.sub(r"^(could you|can you|please)\s+", "", t)
    t = re.sub(r"^(put on|stick on|switch (?:on |to )?|turn on)\s+", "play ", t)
    return t


def regex_route(text: str):
    n = _normalise(text)
    if re.fullmatch(r"stop|pause|resume|next|skip", n):
        return ("playback_control", None, n if n != "skip" else "next")
    if re.fullmatch(r"louder|turn it up", n):
        return ("playback_control", None, "volume_up")
    if re.fullmatch(r"quieter|turn it down", n):
        return ("playback_control", None, "volume_down")
    if "stop everything" in n or "shut up" in n:
        return ("stop_everything", None, None)
    m = re.match(r"^play(?: the| on)?\s+(?:radio\s+)?(.+)$", n)
    if m:
        rest = m.group(1).strip()
        rest = re.sub(r"^radio\s+", "", rest)
        if rest in LIVE_STATIONS:
            return ("play_live_radio", LIVE_STATIONS[rest], None)
        first = rest.split()[0] if rest else ""
        first2 = " ".join(rest.split()[:2]) if rest else ""
        if first2 in LIVE_STATIONS:
            return ("play_live_radio", LIVE_STATIONS[first2], None)
        if first in LIVE_STATIONS:
            return ("play_live_radio", LIVE_STATIONS[first], None)
    return None


# ---- audio + WER --------------------------------------------------------------

def load_wav(path: Path) -> np.ndarray:
    audio, _ = librosa.load(str(path), sr=16000, mono=True)
    return audio.astype(np.float32)


def time_call(fn) -> tuple[float, object]:
    t0 = time.perf_counter()
    out = fn()
    return ((time.perf_counter() - t0) * 1000.0, out)


_WORD_TO_DIGIT_WER = {
    "zero": "0", "one": "1", "two": "2", "three": "3", "four": "4",
    "five": "5", "six": "6", "seven": "7", "eight": "8", "nine": "9", "ten": "10",
}


def normalise_for_wer(text: str) -> str:
    t = text.lower().strip()
    t = t.translate(str.maketrans("", "", string.punctuation))
    # split letter↔digit boundaries: "radio1" -> "radio 1", "1xtra" -> "1 xtra".
    # SenseVoice with ITN glues these; whisper/moonshine usually space them.
    # We do this only for WER scoring, not for regex routing (where "1xtra" needs
    # to stay glued to match the LIVE_STATIONS dict key).
    t = re.sub(r"([a-z])(\d)", r"\1 \2", t)
    t = re.sub(r"(\d)([a-z])", r"\1 \2", t)
    t = re.sub(r"\s+", " ", t).strip()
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
    ap.add_argument("--backend", choices=["moonshine", "whisper-mlx", "sensevoice"],
                    default="moonshine")
    ap.add_argument("--model", default="moonshine/tiny",
                    help="Model name. moonshine: 'moonshine/tiny|base'. "
                         "whisper-mlx: HF repo, e.g. 'mlx-community/whisper-small.en-mlx'.")
    ap.add_argument("--limit", type=int, default=0, help="0 = all entries")
    ap.add_argument("--append", action="store_true",
                    help="append to existing report instead of overwriting")
    ap.add_argument("--label", default="laptop (M4 Pro)",
                    help="hardware label for the report header")
    args = ap.parse_args()

    REPORT_DIR.mkdir(parents=True, exist_ok=True)

    print(f"[spike] backend={args.backend} model={args.model} label={args.label}")
    backend = make_backend(args.backend)

    print(f"[spike] loading manifest {MANIFEST}")
    with MANIFEST.open("rb") as f:
        manifest = tomli.load(f)
    entries = manifest["entry"]
    if args.limit:
        entries = entries[: args.limit]
    print(f"[spike] {len(entries)} entries")

    print(f"[spike] loading model {args.model}")
    model_load_ms = backend.load(args.model)
    print(f"[spike] model load: {model_load_ms:.0f} ms")
    fp = backend.fingerprint()
    print(f"[spike] runtime: {fp['runtime']} providers: {fp['providers']}")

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
        timings: list[float] = []
        hyp = ""
        for _ in range(6):
            ms, out = time_call(lambda: backend.transcribe(audio))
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

        expected_tool = entry.get("tool")
        expected_action = entry.get("action")
        expected_entity = entry.get("entity")
        routed = regex_route(hyp)
        closed_set = expected_tool in {"play_live_radio", "playback_control", "stop_everything"}
        if closed_set:
            ok = (routed is not None
                  and routed[0] == expected_tool
                  and (expected_action is None or routed[2] == expected_action)
                  and (expected_entity is None or routed[1] == expected_entity))
        else:
            ok = True

        if not ok:
            misroutes.append({
                "file": entry["file"], "ref": ref, "hyp": hyp,
                "expected": (expected_tool, expected_entity, expected_action),
                "routed": routed,
            })

        rows.append({
            "file": entry["file"], "ref": ref, "hyp": hyp, "wer": wer,
            "cold_ms": cold_ms, "warm_p50_ms": warm_p50,
            "regex_ok": ok, "closed_set": closed_set, "tool": expected_tool,
        })
        marker = "✓" if (wer is not None and wer < 0.10 and ok) else "✗"
        wer_str = f"{wer*100:5.1f}%" if wer is not None else "  n/a"
        print(f"  [{i+1:3d}/{len(entries)}] {marker} {entry['file']:42s} "
              f"warm_p50={warm_p50:6.1f}ms wer={wer_str}")

    refs_all = [normalise_for_wer(r["ref"]) for r in rows if r["ref"]]
    hyps_all = [normalise_for_wer(r["hyp"]) for r in rows if r["ref"]]
    agg_wer = jiwer.wer(refs_all, hyps_all) if refs_all else 0.0

    warm_all_ms_sorted = sorted(warm_all_ms)
    p50 = statistics.median(warm_all_ms_sorted)
    p95 = warm_all_ms_sorted[int(len(warm_all_ms_sorted) * 0.95) - 1] if warm_all_ms_sorted else 0.0
    studio_p50 = p50 * HW_FACTOR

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
            f"Proceed to write the ASR-server proposal using `{args.model}` ({args.backend})."
        )
    elif (not wer_pass) and latency_pass:
        rec = "**Pivot — WER too high**"
        rationale = (
            f"Latency is fine (p50 {p50:.1f} ms laptop → ~{studio_p50:.1f} ms Studio) "
            f"but WER {agg_wer*100:.2f}% > 10%. Try a different model family."
        )
    elif (not latency_pass) and wer_pass:
        rec = "**Pivot — latency too high**"
        rationale = (
            f"WER {agg_wer*100:.2f}% is acceptable but latency p50 "
            f"{p50:.1f} ms laptop → ~{studio_p50:.1f} ms Studio exceeds the 100 ms "
            f"budget. Try a smaller/faster model."
        )
    elif not regex_pass and wer_pass and latency_pass:
        rec = "**Story A blocked: regex misroutes despite low aggregate WER**"
        rationale = (
            f"Headline numbers (WER {agg_wer*100:.2f}%, p50 {p50:.1f} ms) look "
            f"green but {misroute_count} closed-set utterance(s) misroute. See the "
            f"per-utterance failure analysis."
        )
    else:
        rec = "**Pivot — multiple criteria failed**"
        rationale = (
            f"Latency p50 {p50:.1f} ms laptop / ~{studio_p50:.1f} ms Studio, "
            f"WER {agg_wer*100:.2f}%, {misroute_count} regex misroutes."
        )

    failures = []
    for r in rows:
        flagged = []
        if r["wer"] is not None and r["wer"] > 0.25:
            flagged.append(f"WER {r['wer']*100:.0f}%")
        if not r["regex_ok"]:
            flagged.append("regex misroute")
        if flagged:
            failures.append((r, flagged))

    # Avoid subprocess.check_output here: PyTorch/MPS has loaded threads by now,
    # and fork() in the macOS networking init path can SIGSEGV. platform.processor
    # uses sysctlbyname() in-process via ctypes — no fork.
    cpu = platform.processor() or "?"
    machine = os.uname().machine
    sysctl_out = f"{cpu} / {machine}"

    lines = []
    if not args.append or not REPORT.exists():
        lines.append("# Moonshine ASR spike — Radiobox voice corpus\n")
    lines.append(f"## Run: {args.backend} / {args.model}  ({args.label})\n")
    lines.append(f"- Date: {time.strftime('%Y-%m-%d %H:%M:%S %Z')}")
    lines.append(f"- Hardware: {args.label} — {sysctl_out}")
    lines.append(f"- Python: {sys.version.split()[0]}")
    lines.append(f"- Backend: {args.backend}")
    lines.append(f"- Runtime: {fp['runtime']}")
    lines.append(f"- Providers: {fp['providers']}")
    if fp.get("lib_version"):
        lines.append(f"- Lib version: {fp['lib_version']}")
    lines.append(f"- Model: `{args.model}` (weights sha256[0:16] = `{fp['model_sha16']}`)")
    lines.append(f"- Corpus: {len(rows)} files (manifest: `{MANIFEST}`, {len(manifest['entry'])} entries total)")
    lines.append("")
    lines.append("### Summary")
    lines.append("")
    lines.append("| metric | value | threshold |")
    lines.append("|---|---|---|")
    lines.append(f"| model load (cold) | {model_load_ms:.0f} ms | — |")
    lines.append(f"| process cold (first inference, warm cache) | {process_cold_ms:.0f} ms | — |")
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
