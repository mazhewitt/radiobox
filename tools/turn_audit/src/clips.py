"""Wake-clip filename parsing and NAS pull.

Clip filenames: `<ts>_<turn_id>_c<confidence>.wav`, e.g.
`20260724T175646Z_911ce25a-5cbe-48e5-ad64-f5c6e0247371_c0.9868.wav`
(see satellite/src/wake_clips.py, which writes this format).
"""
from __future__ import annotations

import io
import re
import wave
from dataclasses import dataclass
from pathlib import Path

import nas_transport

_CLIP_RE = re.compile(
    r"^(?P<ts>\d{8}T\d{6}Z)_(?P<turn_id>[0-9a-fA-F-]{36})_c(?P<confidence>[0-9.]+)\.wav$"
)


@dataclass(frozen=True)
class ClipInfo:
    path: Path
    turn_id: str
    ts: str  # raw `YYYYmmddTHHMMSSZ`
    confidence: float


def parse_clip_filename(path: Path) -> ClipInfo | None:
    """Parse a wake-clip filename. Returns None if it doesn't match the
    `<ts>_<turn_id>_c<confidence>.wav` shape."""
    m = _CLIP_RE.match(path.name)
    if not m:
        return None
    return ClipInfo(
        path=path,
        turn_id=m.group("turn_id"),
        ts=m.group("ts"),
        confidence=float(m.group("confidence")),
    )


def list_clips(day_dir: Path) -> list[ClipInfo]:
    """Parse every wake-clip WAV in a `date=YYYY-MM-DD` directory, sorted by
    timestamp. Non-matching files are skipped."""
    if not day_dir.is_dir():
        return []
    out = []
    for p in sorted(day_dir.glob("*.wav")):
        info = parse_clip_filename(p)
        if info is not None:
            out.append(info)
    return out


def window1_end_samples(wav_bytes: bytes) -> int | None:
    """Sample offset where capture window 1 ended, or None for a clip saved
    before the clip tail existed.

    Since .scratch/satellite-post-wake-endpointing/01 the satellite saves
    preroll + window 1 + ~1500 ms of mic audio after window 1 closed, and
    writes `window1_end_samples=N;...` in a RIFF LIST/INFO ICMT chunk after
    the audio (satellite/src/wake_clips.py; format pinned by
    tests/fixtures/wake_clip_with_tail.wav)."""
    if wav_bytes[:4] != b"RIFF" or wav_bytes[8:12] != b"WAVE":
        return None
    pos = 12
    while pos + 8 <= len(wav_bytes):
        cid = wav_bytes[pos : pos + 4]
        size = int.from_bytes(wav_bytes[pos + 4 : pos + 8], "little")
        body = wav_bytes[pos + 8 : pos + 8 + size]
        if cid == b"LIST" and body[:4] == b"INFO":
            sub = 4
            while sub + 8 <= len(body):
                sid = body[sub : sub + 4]
                ssize = int.from_bytes(body[sub + 4 : sub + 8], "little")
                if sid == b"ICMT":
                    text = body[sub + 8 : sub + 8 + ssize].rstrip(b"\0").decode("ascii", "replace")
                    for kv in text.split(";"):
                        key, _, val = kv.partition("=")
                        if key == "window1_end_samples" and val.isdigit():
                            return int(val)
                sub += 8 + ssize + (ssize & 1)
        pos += 8 + size + (size & 1)
    return None


def window1_wav(wav_bytes: bytes) -> bytes:
    """The clip as it was before the tail existed: preroll + window 1. A
    clip with no window-1 marker is returned unchanged (byte-identical).

    Every consumer that treats a clip as "what window 1 heard" -- the
    nightly audit's ground truth, the ASR eval set, wake replay -- reads
    through this; tail analysis asks for the whole file explicitly."""
    end = window1_end_samples(wav_bytes)
    if end is None:
        return wav_bytes
    with wave.open(io.BytesIO(wav_bytes)) as src:
        params = src.getparams()
        frames = src.readframes(min(end, params.nframes))
    out = io.BytesIO()
    with wave.open(out, "wb") as dst:
        dst.setnchannels(params.nchannels)
        dst.setsampwidth(params.sampwidth)
        dst.setframerate(params.framerate)
        dst.writeframes(frames)
    return out.getvalue()


PULL_COMPLETE_SENTINEL = ".complete"


def pull_day_clips(
    *,
    date: str,
    local_root: Path,
    nas_host: str = nas_transport.DEFAULT_NAS_HOST,
) -> Path:
    """tar-over-ssh pull `wake-clips/date=<date>/` down to
    `<local_root>/date=<date>/`. Returns that local directory.

    The skip-if-already-pulled check is gated on a `.complete` sentinel
    file written only after `nas_transport.pull_dir` returns successfully
    -- not on "does the directory have any *.wav files", which a partial
    pull (network drop mid-tar-stream, killed process) can also satisfy,
    silently leaving the audit to run against an incomplete day forever
    (nothing ever re-triggers the pull once *some* clips exist). A
    pre-seeded local clip cache (e.g. a scratchpad copy for a manual
    backfill) needs its own `.complete` file dropped alongside the clips
    for the same reason -- see `--clip-cache-root` usage in
    `openspec/changes/nightly-turn-audit/proposal.md`.
    """
    subdir = f"date={date}"
    dest = local_root / subdir
    sentinel = dest / PULL_COMPLETE_SENTINEL
    if sentinel.is_file():
        return dest
    nas_transport.pull_dir(
        remote_root=nas_transport.WAKE_CLIPS_ROOT,
        remote_subdir=subdir,
        local_dest=local_root,
        nas_host=nas_host,
    )
    sentinel.touch()
    return dest
