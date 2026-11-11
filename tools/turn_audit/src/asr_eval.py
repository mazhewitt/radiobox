"""Prod-corpus ASR eval set: which wake clips are usable, what audio prod's
ASR actually heard, how clips are stratified, and the human gold file.

Design: .scratch/asr-prod-corpus-eval/01-design.md. Pure logic only; the
CLI (asr_eval_cli.py) does the I/O.
"""
from __future__ import annotations

import csv
import io
import os
import random
import re
import tempfile
import wave
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path

from clips import window1_wav
from span_parse import Span

# The satellite saves the wake clip with 2000 ms of pre-detection audio but
# dispatches to ASR with only 600 ms; the captured frames after that are the
# same (satellite/src/config.py DEFAULT_CLIP_PREROLL_MS vs DEFAULT_PREROLL_MS).
# The 2000 ms clip preroll reached the Pi on 2026-08-09: clip minimum length
# jumps 1.04 s -> 2.40 s that day, which mixes both kinds of clip.
PREROLL_CUTOVER_DAY = "2026-08-09"
EXTRA_CLIP_PREROLL_MS = 2000 - 600

GOLD_FLAGS = ("ok", "media", "none")
GOLD_FIELDS = ("clip", "turn_id", "gold", "flag", "labelled_at", "source")
GOLD_SOURCES = ("human", "auto")

# Household vocabulary (deploy/asr-vocabulary.txt) plus the command shapes
# whose argument is a proper noun or free-text item.
_ENTITY_RE = re.compile(
    r"\b(spotify|bbc|radio|6 music|six music|1xtra|world service|shopping list|"
    r"charli|avicii|a-ha|weeknd|placebo|blur|daily mix|release radar|podcast|"
    r"programme|program|play)\b"
)
_TOKEN_RE = re.compile(r"[a-z0-9']+")
SHORT_MAX_TOKENS = 2
_SHORT_FILLER = {"please", "it", "the"}


@dataclass(frozen=True)
class EvalItem:
    clip: str
    turn_id: str
    date: str
    stratum: str


def prod_input_trim_ms(date: str) -> int | None:
    """How much leading audio to drop from a clip saved on `date` to get the
    exact audio prod's ASR was sent. None = can't tell (cutover day)."""
    if date == PREROLL_CUTOVER_DAY:
        return None
    return EXTRA_CLIP_PREROLL_MS if date > PREROLL_CUTOVER_DAY else 0


def trim_wav(wav_bytes: bytes, trim_ms: int) -> bytes:
    """Drop `trim_ms` of leading audio AND any post-window-1 tail
    (.scratch/satellite-post-wake-endpointing/01): prod's ASR was sent the
    600 ms preroll + window 1, never the tail."""
    wav_bytes = window1_wav(wav_bytes)
    with wave.open(io.BytesIO(wav_bytes)) as src:
        params = src.getparams()
        skip = min(params.nframes, params.framerate * trim_ms // 1000)
        src.setpos(skip)
        frames = src.readframes(params.nframes - skip)
    out = io.BytesIO()
    with wave.open(out, "wb") as dst:
        dst.setnchannels(params.nchannels)
        dst.setsampwidth(params.sampwidth)
        dst.setframerate(params.framerate)
        dst.writeframes(frames)
    return out.getvalue()


def window1_bailed(spans: list[Span]) -> dict[str, bool]:
    """turn_id -> whether the first capture window bailed on no-speech."""
    return {
        s.turn_id: bool(s.attrs.get("vad_no_speech_bailed"))
        for s in spans
        if s.stage == "wake.capture" and s.turn_id
    }


def exclusion_reason(record: dict, *, date: str, w1_bailed: dict[str, bool]) -> str | None:
    """Why a turn can't be scored on its clip, or None if it can."""
    if not (record.get("prod_raw_transcript") or "").strip():
        return "no prod transcript"
    if prod_input_trim_ms(date) is None:
        return "preroll cutover day"
    bailed = w1_bailed.get(record["turn_id"])
    if bailed is None:
        return "no wake.capture span"
    if bailed:
        return "window 1 bailed (prod transcribed window 2, not in clip)"
    return None


def stratum(record: dict) -> str:
    if record.get("bucket") == "failure:asr-divergence":
        return "divergence"
    text = (record.get("prod_stripped_transcript") or record.get("prod_raw_transcript") or "")
    tokens = [t for t in _TOKEN_RE.findall(text.lower()) if t not in _SHORT_FILLER]
    if len(tokens) <= SHORT_MAX_TOKENS:
        return "short"
    if _ENTITY_RE.search(text.lower()):
        return "entity"
    return "ordinary"


def pick_holdout(pool: list[EvalItem], quotas: dict[str, int], *, seed: int) -> list[EvalItem]:
    """Deterministic stratified sample. A stratum that can't meet its quota
    gives its shortfall to the others (in quota order), so the total holds."""
    rng = random.Random(seed)
    by: dict[str, list[EvalItem]] = {}
    for item in sorted(pool, key=lambda i: i.clip):
        by.setdefault(item.stratum, []).append(item)
    for items in by.values():
        rng.shuffle(items)
    picked: list[EvalItem] = []
    shortfall = 0
    for s, n in quotas.items():
        take = by.get(s, [])[:n]
        shortfall += n - len(take)
        picked += take
        by[s] = by.get(s, [])[n:]
    for s in quotas:
        if shortfall <= 0:
            break
        extra = by.get(s, [])[:shortfall]
        picked += extra
        shortfall -= len(extra)
    return sorted(picked, key=lambda i: i.clip)


def read_gold(path: Path) -> list[dict]:
    if not path.is_file():
        return []
    with path.open(newline="") as f:
        return list(csv.DictReader(f))


def upsert_gold(
    path: Path, *, clip: str, turn_id: str, gold: str, flag: str, source: str = "human"
) -> None:
    """Insert or replace one clip's label; atomic rewrite so a crash mid-save
    never truncates an hour of labelling."""
    if flag not in GOLD_FLAGS:
        raise ValueError(f"flag must be one of {GOLD_FLAGS}, got {flag!r}")
    if source not in GOLD_SOURCES:
        raise ValueError(f"source must be one of {GOLD_SOURCES}, got {source!r}")
    rows = [r for r in read_gold(path) if r["clip"] != clip]
    rows.append({
        "clip": clip,
        "turn_id": turn_id,
        "gold": gold.strip(),
        "flag": flag,
        "labelled_at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "source": source,
    })
    for r in rows:  # rows written before the source column existed were human
        r["source"] = r.get("source") or "human"
    rows.sort(key=lambda r: r["clip"])
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=path.parent, suffix=".tmp")
    with os.fdopen(fd, "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=GOLD_FIELDS)
        w.writeheader()
        w.writerows(rows)
    os.replace(tmp, path)
