#!/usr/bin/env python3
"""
analyze_turn.py  -  RadioBox voice-turn analyser.

Given a WAV recording of a single voice interaction that contains, in order:
    1. wake word + command   (user speech, e.g. "Hey Jarvis, play radio 4")
    2. a processing gap       (near-silence  <- the latency we care about)
    3. the assistant response (TTS,   e.g. "Playing radio 4")
    4. the resulting audio    (radio content, e.g. "On radio 4 today...")

...it measures turn latency and checks whether the TTS fired correctly, then
emits a JSON report and (optionally) an annotated timeline PNG.

Everything here is DETERMINISTIC. Transcription is the only model in the loop
(mlx-whisper / faster-whisper); the segmentation, timing and acoustic QC are
pure DSP so the numbers are reproducible and CI-safe.

Usage:
    python analyze_turn.py recording.wav \
        --spec turn_spec.yaml \
        --out  report.json \
        --plot timeline.png

Testing without an ASR backend installed:
    python analyze_turn.py recording.wav --regions-json regions.json --no-asr
      (regions.json: [{"text": "hey jarvis play radio 4"}, {"text": "playing radio 4"}, ...]
       texts are matched positionally to the energy-detected regions)
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import dataclass, field, asdict
from difflib import SequenceMatcher
from pathlib import Path
from typing import Optional

import numpy as np

# ----------------------------------------------------------------------------
# Optional dependencies (all gated so the core still runs without them)
# ----------------------------------------------------------------------------
try:
    import soundfile as sf
    _HAVE_SF = True
except Exception:
    _HAVE_SF = False

try:
    import pyloudnorm as pyln
    _HAVE_LOUDNORM = True
except Exception:
    _HAVE_LOUDNORM = False

try:
    import yaml
    _HAVE_YAML = True
except Exception:
    _HAVE_YAML = False


# ----------------------------------------------------------------------------
# Defaults (all overridable via the spec file)
# ----------------------------------------------------------------------------
DEFAULT_SPEC = {
    # Expected script. Matching is fuzzy + digit-word aware.
    "wake": "hey jarvis",
    "command": "play radio 4",
    "response": "playing radio 4",
    "content_marker": "radio 4",       # a phrase expected once the source is playing
    # VAD / segmentation
    "vad_margin_db": 12.0,             # speech = noise_floor + this many dB
    "min_gap_ms": 180,                 # silences shorter than this don't split a region
    "min_region_ms": 120,              # drop blips shorter than this
    # Latency expectations (used only to colour the verdict)
    "max_response_latency_ms": 2500,   # command end -> TTS start
    "max_action_latency_ms": 4000,     # TTS end -> source audio start
    # TTS quality gates
    "tts_min_dbfs": -30.0,             # too quiet below this
    "tts_max_true_peak_dbfs": -1.0,    # headroom; above this = risk of clipping
    "tts_max_clipped_pct": 0.05,       # % of samples at full scale
    "tts_max_internal_gap_ms": 250,    # silent gap inside TTS => dropout/underrun
    "match_threshold": 0.72,           # fuzzy score to accept a transcript match
    "clip_threshold": 0.997,           # |x| at/above this (float scale) counts as clipped
    # Head-clipping detection (missing START of the TTS — the RadioBox
    # "…eather, Tomorrow in Küsnacht" bug). Both are optional inputs:
    "expected_response_latency_ms": None,  # server-side command-end -> playback-start (from spans)
    "head_tolerance_ms": 350,              # slack before declaring the head missing
    "reference_wav": None,                 # expected TTS rendered with the same voice (piper)
    "xcorr_min_quality": 0.5,              # normalised corr below this = alignment not trusted
}

FRAME_MS = 20
HOP_MS = 10
NEG_INF_DB = -120.0


# ----------------------------------------------------------------------------
# Data model
# ----------------------------------------------------------------------------
@dataclass
class Region:
    onset_s: float
    offset_s: float
    text: str = ""
    role: str = ""            # user | response | content | (unassigned)
    rms_dbfs: float = NEG_INF_DB
    peak_dbfs: float = NEG_INF_DB
    clipped_pct: float = 0.0
    lufs: Optional[float] = None
    internal_gaps_ms: list = field(default_factory=list)

    @property
    def duration_ms(self) -> float:
        return (self.offset_s - self.onset_s) * 1000.0


# ----------------------------------------------------------------------------
# Audio IO + DSP
# ----------------------------------------------------------------------------
def _convert_to_wav(path: str) -> str:
    """Convert m4a/aac/etc. to a temp 16-bit WAV via afconvert (macOS) or ffmpeg.

    Phone recordings (iPhone Voice Memos) arrive as .m4a, which libsndfile
    cannot read. Returns the temp WAV path; raises if no converter is present.
    """
    import shutil
    import subprocess
    import tempfile
    out = tempfile.NamedTemporaryFile(suffix=".wav", delete=False).name
    if shutil.which("afconvert"):
        cmd = ["afconvert", "-f", "WAVE", "-d", "LEI16", path, out]
    elif shutil.which("ffmpeg"):
        cmd = ["ffmpeg", "-y", "-loglevel", "error", "-i", path, out]
    else:
        raise RuntimeError(
            f"{path} is not a WAV and neither afconvert nor ffmpeg is available to convert it."
        )
    subprocess.run(cmd, check=True, capture_output=True)
    return out


def load_audio(path: str):
    """Return (mono float64 in [-1, 1], sample_rate). Non-WAV inputs (e.g. the
    .m4a a phone records) are transparently converted first."""
    if not str(path).lower().endswith(".wav"):
        path = _convert_to_wav(path)
    if _HAVE_SF:
        x, sr = sf.read(path, always_2d=False)
        x = np.asarray(x, dtype=np.float64)
        if x.ndim == 2:                       # downmix to mono
            x = x.mean(axis=1)
    else:
        # Fallback: stdlib wave for PCM WAV only.
        import wave
        with wave.open(path, "rb") as w:
            sr = w.getframerate()
            n = w.getnframes()
            ch = w.getnchannels()
            sw = w.getsampwidth()
            raw = w.readframes(n)
        dtype = {1: np.int8, 2: np.int16, 4: np.int32}[sw]
        x = np.frombuffer(raw, dtype=dtype).astype(np.float64)
        if ch > 1:
            x = x.reshape(-1, ch).mean(axis=1)
        x /= float(np.iinfo(dtype).max)
    return x.astype(np.float64), int(sr)


def frame_dbfs(x: np.ndarray, sr: int):
    """Per-frame RMS in dBFS. Returns (dbfs[], frame_centre_times[])."""
    frame = int(sr * FRAME_MS / 1000)
    hop = int(sr * HOP_MS / 1000)
    if len(x) < frame:
        return np.array([NEG_INF_DB]), np.array([0.0])
    n = 1 + (len(x) - frame) // hop
    idx = np.arange(frame)[None, :] + hop * np.arange(n)[:, None]
    frames = x[idx]
    rms = np.sqrt(np.mean(frames ** 2, axis=1) + 1e-12)
    dbfs = 20.0 * np.log10(np.maximum(rms, 1e-12))
    times = (hop * np.arange(n) + frame / 2) / sr
    return dbfs, times


def detect_clipping(x: np.ndarray, thresh: float):
    """Fraction of samples at/above full scale, plus run count (plateaus)."""
    hot = np.abs(x) >= thresh
    pct = 100.0 * hot.mean()
    edges = np.diff(hot.astype(np.int8))
    runs = int((edges == 1).sum()) + int(hot[0])
    return pct, runs


def true_peak_dbfs(x: np.ndarray) -> float:
    """Simple sample-peak in dBFS (not oversampled true-peak, but adequate)."""
    peak = float(np.max(np.abs(x))) if len(x) else 0.0
    return 20.0 * np.log10(max(peak, 1e-12))


def energy_vad(dbfs: np.ndarray, times: np.ndarray, spec: dict):
    """Threshold the dBFS envelope into speech regions (list[Region])."""
    finite = dbfs[np.isfinite(dbfs)]
    if finite.size == 0:
        return []
    noise_floor = float(np.percentile(finite, 10))
    thr = noise_floor + spec["vad_margin_db"]
    speech = dbfs > thr

    regions = []
    i = 0
    n = len(speech)
    hop_s = HOP_MS / 1000.0
    min_gap_frames = max(1, int(spec["min_gap_ms"] / HOP_MS))
    while i < n:
        if speech[i]:
            j = i
            gap = 0
            k = i
            while k < n:
                if speech[k]:
                    j = k
                    gap = 0
                else:
                    gap += 1
                    if gap > min_gap_frames:
                        break
                k += 1
            onset = float(times[i])
            offset = float(times[j])
            regions.append(Region(onset_s=onset, offset_s=offset))
            i = k
        else:
            i += 1

    min_dur = spec["min_region_ms"] / 1000.0
    return [r for r in regions if (r.offset_s - r.onset_s) >= min_dur]


def internal_gaps(x: np.ndarray, sr: int, region: Region, spec: dict):
    """Silent gaps inside a region longer than tts_max_internal_gap_ms."""
    a = int(region.onset_s * sr)
    b = int(region.offset_s * sr)
    seg = x[a:b]
    if len(seg) < int(sr * FRAME_MS / 1000):
        return []
    dbfs, times = frame_dbfs(seg, sr)
    finite = dbfs[np.isfinite(dbfs)]
    if finite.size == 0:
        return []
    # A dropout is genuine near-silence *inside* otherwise-loud speech, not the
    # normal inter-syllable envelope dip. Threshold well below the region peak.
    peak = float(np.max(finite))
    thr = min(peak - 40.0, -50.0)
    silent = dbfs < thr
    gaps = []
    i = 0
    while i < len(silent):
        if silent[i]:
            j = i
            while j < len(silent) and silent[j]:
                j += 1
            dur_ms = (j - i) * HOP_MS
            if dur_ms >= spec["tts_max_internal_gap_ms"]:
                gaps.append(round(dur_ms, 1))
            i = j
        else:
            i += 1
    return gaps


def region_acoustics(x: np.ndarray, sr: int, region: Region, spec: dict, meter=None):
    a = int(region.onset_s * sr)
    b = int(region.offset_s * sr)
    seg = x[a:b]
    if len(seg) == 0:
        return
    rms = float(np.sqrt(np.mean(seg ** 2) + 1e-12))
    region.rms_dbfs = round(20.0 * np.log10(max(rms, 1e-12)), 2)
    region.peak_dbfs = round(true_peak_dbfs(seg), 2)
    region.clipped_pct = round(detect_clipping(seg, spec["clip_threshold"])[0], 4)
    region.internal_gaps_ms = internal_gaps(x, sr, region, spec)
    if meter is not None and len(seg) >= int(0.4 * sr):  # LUFS needs ~400ms
        try:
            region.lufs = round(float(meter.integrated_loudness(seg)), 2)
        except Exception:
            region.lufs = None


def linear_envelope(x: np.ndarray, sr: int) -> np.ndarray:
    """Per-frame RMS envelope (linear, hop-domain @ HOP_MS). Sample-rate independent."""
    frame = int(sr * FRAME_MS / 1000)
    hop = int(sr * HOP_MS / 1000)
    if len(x) < frame:
        return np.zeros(1)
    n = 1 + (len(x) - frame) // hop
    idx = np.arange(frame)[None, :] + hop * np.arange(n)[:, None]
    return np.sqrt(np.mean(x[idx] ** 2, axis=1) + 1e-12)


def reference_head_offset(x, sr, ref, ref_sr, search_start_s, resp_onset_s, resp_offset_s, spec):
    """Align a rendered reference of the EXPECTED TTS against the capture and
    measure how much of the reference's head is missing from the room audio.

    Envelope-domain normalised cross-correlation (level/EQ-robust, immune to
    the ASR hallucinating the clipped words back). Returns a dict:
      ref_start_s   — where the reference's t=0 lands on the capture timeline
      head_missing_ms — max(0, resp_onset - ref_start): audio the room never got
      quality       — peak normalised correlation in [0, 1]
    """
    def _env(sig, rate):
        # Log-domain, floor-clamped, syllable-rate smoothed: robust to codec
        # (m4a phone recordings), level and EQ differences vs the reference.
        e = 20.0 * np.log10(np.maximum(linear_envelope(sig, rate), 1e-6))
        e = np.maximum(e, -60.0)
        k = 5  # 50 ms moving average
        return np.convolve(e, np.ones(k) / k, mode="same")

    env_c = _env(x, sr)
    env_r = _env(ref, ref_sr)
    hop_s = HOP_MS / 1000.0
    m = len(env_r)
    # Slide the AUDIBLE captured tail along the reference: which offset into the
    # reference does the room audio's onset correspond to? Audio correlates
    # against audio (the missing head never enters the window), so the peak at
    # the true offset stays sharp even for large clips.
    # Window = the audible response region only (never the gap after it), so a
    # clipped capture (short region) still slides along the longer reference.
    # Trim 10% off each edge: VAD boundaries are codec/room dependent and edge
    # mismatch is what dents the correlation, not the syllabic core.
    dur_h = int((resp_offset_s - resp_onset_s) / hop_s)
    trim = dur_h // 10
    c0 = int(resp_onset_s / hop_s) + trim
    k = min(dur_h - 2 * trim, m, len(env_c) - c0)
    if k < int(0.5 / hop_s):
        return {"quality": 0.0}
    c = env_c[c0:c0 + k] - env_c[c0:c0 + k].mean()
    nc = float(np.sqrt((c ** 2).sum()))
    best_o, best_q = None, -1.0
    for o in range(0, m - k + 1):
        seg = env_r[o:o + k] - env_r[o:o + k].mean()
        nr = float(np.sqrt((seg ** 2).sum()))
        if nr < 1e-9 or nc < 1e-9:
            continue
        q = float(np.dot(seg, c) / (nr * nc))
        if q > best_q:
            best_q, best_o = q, o
    if best_o is None:
        return {"quality": 0.0}
    # ref t=0 lands at (c0 - best_o) on the capture timeline; whatever of the
    # reference precedes the audible onset never reached the room.
    ref_start_s = (c0 - best_o) * hop_s
    head_missing_ms = max(0.0, (resp_onset_s - ref_start_s) * 1000.0)
    return {
        "ref_start_s": round(ref_start_s, 3),
        "head_missing_ms": round(head_missing_ms, 1),
        "quality": round(best_q, 3),
    }


# ----------------------------------------------------------------------------
# Transcription (optional) + text matching
# ----------------------------------------------------------------------------
_DIGIT_WORDS = {
    "0": "zero", "1": "one", "2": "two", "3": "three", "4": "four",
    "5": "five", "6": "six", "7": "seven", "8": "eight", "9": "nine",
}


def normalise(text: str) -> str:
    text = text.lower()
    text = re.sub(r"[^\w\s]", " ", text)
    tokens = [_DIGIT_WORDS.get(t, t) for t in text.split()]
    return " ".join(tokens)


def fuzzy(a: str, b: str) -> float:
    """0..1 similarity, digit-word normalised, order-insensitive-ish."""
    na, nb = normalise(a), normalise(b)
    if not na or not nb:
        return 0.0
    ratio = SequenceMatcher(None, na, nb).ratio()
    sa, sb = set(na.split()), set(nb.split())
    jacc = len(sa & sb) / len(sa | sb) if (sa | sb) else 0.0
    return max(ratio, jacc)


def transcribe(path: str, backend: str = "auto"):
    """Return list of {word, start, end}. Empty list if no backend."""
    if backend in ("auto", "mlx"):
        try:
            import mlx_whisper
            r = mlx_whisper.transcribe(path, word_timestamps=True)
            words = []
            for seg in r.get("segments", []):
                for w in seg.get("words", []):
                    words.append({"word": w["word"].strip(),
                                  "start": float(w["start"]),
                                  "end": float(w["end"])})
            if words:
                return words
        except Exception as e:
            if backend == "mlx":
                print(f"[warn] mlx-whisper failed: {e}", file=sys.stderr)
    if backend in ("auto", "faster"):
        try:
            from faster_whisper import WhisperModel
            model = WhisperModel("base.en", device="cpu", compute_type="int8")
            segs, _ = model.transcribe(path, word_timestamps=True)
            words = []
            for seg in segs:
                for w in (seg.words or []):
                    words.append({"word": w.word.strip(),
                                  "start": float(w.start),
                                  "end": float(w.end)})
            return words
        except Exception as e:
            if backend == "faster":
                print(f"[warn] faster-whisper failed: {e}", file=sys.stderr)
    return []


def text_in_span(words, onset, offset) -> str:
    return " ".join(w["word"] for w in words
                    if onset - 0.15 <= (w["start"] + w["end"]) / 2 <= offset + 0.15)


# ----------------------------------------------------------------------------
# Role assignment + latency
# ----------------------------------------------------------------------------
def assign_roles(regions, words, spec):
    """Label regions by STRUCTURE (order + gaps), not by text.

    The command ("play radio 4") and the TTS response ("playing radio 4") are
    lexically near-identical, so text matching cannot reliably tell them apart.
    The temporal structure can: user speech comes first, then a gap, then the
    response, then the source audio. Text is used only to (a) refine the
    command-end boundary and (b) handle a wake/command split, never to locate.
    """
    for r in regions:
        if words and not r.text:
            r.text = text_in_span(words, r.onset_s, r.offset_s)

    if not regions:
        return {}
    n = len(regions)

    # User turn = region 0 (wake + command spoken contiguously, the norm).
    # Split correction: if region 0 has the wake word but not the command and
    # region 1 does, the user paused mid-phrase — treat both as the user turn.
    user_end_idx = 0
    if any(r.text for r in regions) and n >= 3:
        r0_cmd = fuzzy(regions[0].text, spec["command"]) >= spec["match_threshold"]
        r0_wake = fuzzy(regions[0].text, spec["wake"]) >= spec["match_threshold"]
        r1_cmd = fuzzy(regions[1].text, spec["command"]) >= spec["match_threshold"]
        if r0_wake and not r0_cmd and r1_cmd:
            user_end_idx = 1
    for i in range(user_end_idx + 1):
        regions[i].role = "user"
    user_region = regions[user_end_idx]

    # Command offset: exact end of the command's last word if ASR is available,
    # else the user region's energy offset.
    cmd_off = user_region.offset_s
    if words:
        cmd_words = normalise(spec["command"]).split()
        last = cmd_words[-1] if cmd_words else None
        cand = [w["end"] for w in words
                if last and normalise(w["word"]) == last
                and user_region.onset_s - 0.15 <= w["start"] <= user_region.offset_s + 0.4]
        if cand:
            cmd_off = min(cand, key=lambda t: abs(t - user_region.offset_s))

    # Response = first unlabelled region after the command ends (the TTS).
    resp = None
    for r in regions:
        if r.role == "" and r.onset_s > cmd_off + 0.02:
            r.role = "response"
            resp = r
            break

    # Content = the marker-matching region after the response, else the longest.
    if resp is not None:
        after = [r for r in regions if r.role == "" and r.onset_s > resp.offset_s + 0.02]
        content = next((r for r in after if r.text
                        and fuzzy(r.text, spec["content_marker"]) >= spec["match_threshold"]), None)
        if content is None and after:
            content = max(after, key=lambda r: r.duration_ms)
        if content is not None:
            content.role = "content"

    return {"user_end_idx": user_end_idx, "command_offset_s": cmd_off}


# ----------------------------------------------------------------------------
# Report
# ----------------------------------------------------------------------------
def build_report(path, x, sr, regions, roles, spec, ref_match=None):
    dur = len(x) / sr
    whole_clip_pct, whole_runs = detect_clipping(x, spec["clip_threshold"])

    def find(role):
        return next((r for r in regions if r.role == role), None)

    user = find("user")
    resp = find("response")
    content = find("content")
    cmd_off = roles.get("command_offset_s") if roles else None

    latency = {}
    if resp is not None and cmd_off is not None:
        latency["response_latency_ms"] = round((resp.onset_s - cmd_off) * 1000, 1)
    if resp is not None:
        latency["tts_duration_ms"] = round(resp.duration_ms, 1)
    if content is not None and resp is not None:
        latency["action_latency_ms"] = round((content.onset_s - resp.offset_s) * 1000, 1)
    if content is not None and cmd_off is not None:
        latency["end_to_end_ms"] = round((content.onset_s - cmd_off) * 1000, 1)

    # --- TTS quality checks ---
    checks = []

    def add(name, ok, detail):
        checks.append({"check": name, "pass": bool(ok), "detail": detail})

    if resp is None:
        add("tts_present", False, "No speech region found after the command — TTS likely did not fire.")
    else:
        add("tts_present", True, f"TTS region at {resp.onset_s:.2f}-{resp.offset_s:.2f}s.")
        score = fuzzy(resp.text, spec["response"]) if resp.text else None
        if score is not None:
            add("tts_transcript_match", score >= spec["match_threshold"],
                f"heard '{resp.text.strip()}' vs expected '{spec['response']}' (score {score:.2f}).")
        add("tts_loudness", resp.rms_dbfs >= spec["tts_min_dbfs"],
            f"RMS {resp.rms_dbfs} dBFS"
            + (f", {resp.lufs} LUFS" if resp.lufs is not None else "")
            + f" (min {spec['tts_min_dbfs']} dBFS).")
        add("tts_no_clipping",
            resp.clipped_pct <= spec["tts_max_clipped_pct"] and resp.peak_dbfs <= spec["tts_max_true_peak_dbfs"],
            f"peak {resp.peak_dbfs} dBFS, {resp.clipped_pct}% clipped "
            f"(limits {spec['tts_max_true_peak_dbfs']} dBFS / {spec['tts_max_clipped_pct']}%).")
        add("tts_no_dropouts", len(resp.internal_gaps_ms) == 0,
            "no internal silences" if not resp.internal_gaps_ms
            else f"internal silent gap(s): {resp.internal_gaps_ms} ms (underrun?).")

    if "response_latency_ms" in latency:
        add("response_latency", latency["response_latency_ms"] <= spec["max_response_latency_ms"],
            f"{latency['response_latency_ms']} ms (max {spec['max_response_latency_ms']} ms).")
    if "action_latency_ms" in latency:
        add("action_latency", latency["action_latency_ms"] <= spec["max_action_latency_ms"],
            f"{latency['action_latency_ms']} ms (max {spec['max_action_latency_ms']} ms).")

    # --- Head-clipping checks (missing START of the TTS) ---
    # (a) Against the server-side expected latency (from radiobox spans): both
    # sides measure from command-end, so no clock sync is needed.
    exp = spec.get("expected_response_latency_ms")
    tol = spec.get("head_tolerance_ms", 350)
    if exp is not None and "response_latency_ms" in latency:
        missing = max(0.0, latency["response_latency_ms"] - float(exp))
        latency["head_missing_ms_latency"] = round(missing, 1)
        add("tts_head_latency", missing <= tol,
            f"acoustic onset {latency['response_latency_ms']} ms after command end vs "
            f"{exp} ms expected from spans -> ~{missing:.0f} ms of head unaccounted for "
            f"(tolerance {tol} ms).")
    # (b) Against a rendered reference of the expected TTS (envelope xcorr —
    # immune to the ASR hallucinating the clipped words back).
    if ref_match is not None and resp is not None:
        q = ref_match.get("quality", 0.0)
        if q >= spec.get("xcorr_min_quality", 0.5):
            missing = ref_match["head_missing_ms"]
            latency["head_missing_ms_xcorr"] = missing
            latency["ref_match_quality"] = q
            add("tts_head_xcorr", missing <= tol,
                f"reference aligns at {ref_match['ref_start_s']} s (corr {q}); "
                f"~{missing:.0f} ms of the reference's head is absent from the room audio "
                f"(tolerance {tol} ms).")
        else:
            add("tts_head_xcorr", True,
                f"UNRELIABLE — reference alignment quality {q} below "
                f"{spec.get('xcorr_min_quality', 0.5)}; not judged. Check the reference "
                f"voice/text matches the actual reply.")

    overall = all(c["pass"] for c in checks) if checks else False

    return {
        "file": str(path),
        "duration_s": round(dur, 3),
        "sample_rate": sr,
        "overall_pass": overall,
        "latency_ms": latency,
        "checks": checks,
        "regions": [
            {k: v for k, v in asdict(r).items()} for r in regions
        ],
        "file_clipping": {"clipped_pct": round(whole_clip_pct, 4), "clip_runs": whole_runs},
    }


# ----------------------------------------------------------------------------
# Plot
# ----------------------------------------------------------------------------
def plot_timeline(x, sr, regions, roles, report, out_png):
    try:
        import matplotlib
        matplotlib.use("Agg")
        import matplotlib.pyplot as plt
    except Exception as e:
        print(f"[warn] plotting unavailable: {e}", file=sys.stderr)
        return
    t = np.arange(len(x)) / sr
    fig, ax = plt.subplots(figsize=(12, 3.4))
    ax.plot(t, x, lw=0.4, color="#3a3a3a")
    colours = {"user": "#4C9BE8", "response": "#5FB477", "content": "#E8A33D"}
    for r in regions:
        ax.axvspan(r.onset_s, r.offset_s, color=colours.get(r.role, "#cccccc"),
                   alpha=0.28, lw=0)
        label = r.role or "?"
        ax.text((r.onset_s + r.offset_s) / 2, 0.92, label, ha="center",
                va="top", fontsize=8, transform=ax.get_xaxis_transform())
    cmd_off = roles.get("command_offset_s") if roles else None
    if cmd_off is not None:
        ax.axvline(cmd_off, color="#c0392b", ls="--", lw=1)
    lat = report["latency_ms"]
    bits = [f"{k}={v}" for k, v in lat.items()]
    ax.set_title(("PASS" if report["overall_pass"] else "FAIL") + "  |  " + "  ".join(bits),
                 fontsize=9, loc="left")
    ax.set_xlabel("time (s)")
    ax.set_yticks([])
    ax.set_xlim(0, t[-1] if len(t) else 1)
    fig.tight_layout()
    fig.savefig(out_png, dpi=130)
    plt.close(fig)


# ----------------------------------------------------------------------------
# CLI
# ----------------------------------------------------------------------------
def load_spec(spec_path):
    spec = dict(DEFAULT_SPEC)
    if spec_path:
        p = Path(spec_path)
        raw = p.read_text()
        if p.suffix in (".yaml", ".yml"):
            if not _HAVE_YAML:
                print("[warn] pyyaml not installed; ignoring spec.", file=sys.stderr)
                return spec
            user = yaml.safe_load(raw) or {}
        else:
            user = json.loads(raw)
        spec.update(user)
    return spec


def main(argv=None):
    ap = argparse.ArgumentParser(description="Analyse a RadioBox voice turn WAV.")
    ap.add_argument("wav")
    ap.add_argument("--spec", default=None, help="YAML/JSON spec overriding defaults.")
    ap.add_argument("--out", default=None, help="Write JSON report here.")
    ap.add_argument("--plot", default=None, help="Write annotated timeline PNG here.")
    ap.add_argument("--asr", default="auto", choices=["auto", "mlx", "faster"])
    ap.add_argument("--no-asr", action="store_true", help="Skip transcription.")
    ap.add_argument("--regions-json", default=None,
                    help="Positional region texts for testing without ASR.")
    ap.add_argument("--expected-response-latency-ms", type=float, default=None,
                    help="Server-side command-end -> playback-start latency (from spans); "
                         "enables the tts_head_latency check.")
    ap.add_argument("--reference-wav", default=None,
                    help="The EXPECTED TTS rendered with the same voice (e.g. piper); "
                         "enables the tts_head_xcorr check.")
    args = ap.parse_args(argv)

    spec = load_spec(args.spec)
    if args.expected_response_latency_ms is not None:
        spec["expected_response_latency_ms"] = args.expected_response_latency_ms
    if args.reference_wav is not None:
        spec["reference_wav"] = args.reference_wav
    x, sr = load_audio(args.wav)

    dbfs, times = frame_dbfs(x, sr)
    regions = energy_vad(dbfs, times, spec)

    meter = pyln.Meter(sr) if _HAVE_LOUDNORM else None
    for r in regions:
        region_acoustics(x, sr, r, spec, meter)

    words = []
    if not args.no_asr and not args.regions_json:
        words = transcribe(args.wav, args.asr)
    if args.regions_json:
        texts = json.loads(Path(args.regions_json).read_text())
        for r, item in zip(regions, texts):
            r.text = item["text"] if isinstance(item, dict) else str(item)

    roles = assign_roles(regions, words, spec)

    ref_match = None
    if spec.get("reference_wav"):
        resp = next((r for r in regions if r.role == "response"), None)
        cmd_off = roles.get("command_offset_s") if roles else None
        if resp is not None and cmd_off is not None:
            ref, ref_sr = load_audio(spec["reference_wav"])
            ref_match = reference_head_offset(x, sr, ref, ref_sr, cmd_off,
                                              resp.onset_s, resp.offset_s, spec)

    report = build_report(args.wav, x, sr, regions, roles, spec, ref_match=ref_match)

    if args.plot:
        plot_timeline(x, sr, regions, roles, report, args.plot)

    out = json.dumps(report, indent=2)
    if args.out:
        Path(args.out).write_text(out)
    print(out)
    return 0 if report["overall_pass"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
