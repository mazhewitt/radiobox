"""Wake-clip filename parsing and NAS pull.

Clip filenames: `<ts>_<turn_id>_c<confidence>.wav`, e.g.
`20260724T175646Z_911ce25a-5cbe-48e5-ad64-f5c6e0247371_c0.9868.wav`
(see satellite/src/wake_clips.py, which writes this format).
"""
from __future__ import annotations

import re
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
