"""`radiobox-wake-verifier sync`: pull new wake clips + span archives from
the NAS into the local corpus since the last run's high-water mark.

Layout under the corpus dir: `clips/date=*/*.wav`, `spans/date=*/spans.ndjson`,
`.sync-state.json` (the high-water mark) and `span-labels.json` (turn_id ->
bool from the `wake_labels` 20 s follow-up join over every local span day).

Which days to pull is decided per file, not by date order: one cheap remote
listing (`find | wc -c`, name + size per `date=` dir) is compared with the
local copy and only days that differ are pulled. Date order alone would miss
late arrivals: the satellite spool re-uploads failed clips into their own
(older) `date=` dir, and the span exporter backfills old days after an
outage. A truncated local file (killed pull) differs in size, so it is
re-pulled too. The high-water mark (newest local clip day) only moves after
every pull succeeded, never backwards, and the state file is replaced
atomically. Every NAS call is bounded by a timeout.
"""
from __future__ import annotations

import json
import os
import subprocess
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable

import nas_transport
from wake_labels import load_span_index, span_labels

CLIPS_ROOT = nas_transport.WAKE_CLIPS_ROOT
SPANS_ROOT = "/volume1/docker/radiobox-logs/spans"
STATE_FILE = ".sync-state.json"
SPAN_LABELS_FILE = "span-labels.json"
LIST_TIMEOUT_S = 60
PULL_TIMEOUT_S = 300  # one date= dir: a day of clips is a few MB on the LAN
_LOCAL = {CLIPS_ROOT: "clips", SPANS_ROOT: "spans"}

Listing = dict[str, dict[str, int]]  # {"date=X": {filename: size}}


@dataclass
class SyncResult:
    high_water: str | None
    new_days: list[str] = field(default_factory=list)  # clip days that gained clips
    new_clips: list[str] = field(default_factory=list)  # "date=X/name.wav"
    message: str = ""


def parse_remote_listing(out: str) -> Listing:
    """Parse `find . -path './date=*' -type f -exec wc -c {} +` output."""
    listing: Listing = {}
    for line in out.splitlines():
        parts = line.split(None, 1)
        if len(parts) != 2 or not parts[0].isdigit():
            continue
        path = parts[1].removeprefix("./").split("/")
        if len(path) != 2 or not path[0].startswith("date="):
            continue  # the `total` line, or anything nested deeper
        listing.setdefault(path[0], {})[path[1]] = int(parts[0])
    return listing


def ssh_list_files(remote_root: str, *, nas_host: str = nas_transport.DEFAULT_NAS_HOST) -> Listing:
    out = subprocess.run(
        ["ssh", nas_host, f"cd {remote_root} && find . -path './date=*' -type f -exec wc -c {{}} +"],
        capture_output=True, text=True, timeout=LIST_TIMEOUT_S, check=True,
    ).stdout
    return parse_remote_listing(out)


def _local_listing(root: Path) -> Listing:
    return {
        d.name: {f.name: f.stat().st_size for f in d.iterdir() if f.is_file()}
        for d in sorted(root.glob("date=*")) if d.is_dir()
    }


def _clip_names(root: Path) -> set[str]:
    return {f"{p.parent.name}/{p.name}" for p in root.glob("date=*/*.wav")}


def _read_mark(corpus: Path) -> str | None:
    try:
        return json.loads((corpus / STATE_FILE).read_text())["high_water"]
    except (OSError, ValueError, KeyError, TypeError):
        return None


def _write_atomic(path: Path, text: str) -> None:
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(text)
    os.replace(tmp, path)


def sync(
    corpus: Path,
    *,
    list_files: Callable[[str], Listing] = ssh_list_files,
    pull: Callable[..., None] = nas_transport.pull_dir,
) -> SyncResult:
    corpus.mkdir(parents=True, exist_ok=True)
    mark = _read_mark(corpus)
    clips_dir = corpus / "clips"
    clips_before = _clip_names(clips_dir)
    pulled = 0
    for root, local in _LOCAL.items():
        have = _local_listing(corpus / local)
        for subdir, files in sorted(list_files(root).items()):
            local_files = have.get(subdir, {})
            if any(local_files.get(name) != size for name, size in files.items()):
                pull(remote_root=root, remote_subdir=subdir,
                     local_dest=corpus / local, timeout=PULL_TIMEOUT_S)
                pulled += 1

    new_clips = sorted(_clip_names(clips_dir) - clips_before)
    new_days = sorted({c.split("/")[0].removeprefix("date=") for c in new_clips})
    days = [p.name.removeprefix("date=") for p in clips_dir.glob("date=*")]
    high = max([d for d in (*days, mark) if d], default=None)
    if high != mark:  # also repairs a missing/corrupt state file
        _write_atomic(corpus / STATE_FILE, json.dumps({"high_water": high}))
    if not pulled:
        return SyncResult(high, [], [], f"nothing new since {high}; local corpus matches the NAS")

    lines = (ln for f in sorted((corpus / "spans").glob("date=*/spans.ndjson")) for ln in f.open())
    _write_atomic(corpus / SPAN_LABELS_FILE, json.dumps(span_labels(load_span_index(lines)), indent=1))
    return SyncResult(
        high, new_days, new_clips,
        f"pulled {pulled} day dir(s): {len(new_clips)} new clip(s) on {len(new_days)} day(s); high-water {high}",
    )
