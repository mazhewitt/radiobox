"""The satellite image ships the full canned phrase set and the loader reads it.

Static proof (no image build): the Containerfile copies sounds/canned/ to the
directory the loader defaults to, the build-context ignore file does not strip
those WAVs, every manifest id has a committed WAV (cues included), and on
import (startup) the satellite builds its ack set and flat id->path view from
that manifest.
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

import canned

REPO = Path(__file__).resolve().parents[2]
CANNED_SRC = REPO / "sounds" / "canned"
CONTAINERFILE = REPO / "satellite" / "Containerfile"
IGNORE = REPO / ".containerignore"


def _ignored(rel: str, pat: str) -> bool:
    """Dockerignore-style match: `*` does not cross `/`; a directory pattern
    (trailing `/` or bare name) also excludes everything beneath it."""
    pat = pat.rstrip("/")
    rx = "".join("[^/]*" if c == "*" else re.escape(c) for c in pat)
    return re.fullmatch(rx + r"(/.*)?", rel) is not None


def _manifest_ids() -> dict[str, list[str]]:
    data = tomllib.loads((CANNED_SRC / "manifest.toml").read_text())
    return {s: list(e) for s, e in data.items() if isinstance(e, dict)}


# spec: wake-word-loop/satellite-container-ships-the-canned-phrase-set-including-the-tick-cue
def test_container_ships_canned_set_and_loader_reads_manifest():
    # 1. Containerfile copies the whole canned dir to the loader's directory.
    text = CONTAINERFILE.read_text()
    m = re.search(r"^COPY\s+sounds/canned/\s+(\S+)\s*$", text, re.M)
    assert m, "Containerfile must COPY sounds/canned/ into the image"
    dest = m.group(1)
    assert dest == "/opt/radiobox/canned/"
    assert dest.rstrip("/") == "/opt/radiobox/canned"
    # the loader's default directory is that same image path
    src = (REPO / "satellite" / "src" / "canned.py").read_text()
    assert re.search(r'RADIOBOX_CANNED_DIR",\s*"' + re.escape(dest.rstrip("/")) + '"', src)

    # 2. The build-context ignore file does not strip any canned WAV/manifest.
    patterns = [
        l.strip() for l in IGNORE.read_text().splitlines()
        if l.strip() and not l.startswith("#")
    ]
    shipped = ["manifest.toml"] + [p.name for p in CANNED_SRC.glob("*.wav")]
    for name in shipped:
        rel = f"sounds/canned/{name}"
        for pat in patterns:
            assert not _ignored(rel, pat), (rel, pat)

    # 3. Every WAV listed in the manifest exists, including cues boop and tick.
    ids = _manifest_ids()
    assert {"boop", "tick"} <= set(ids["cues"])
    all_ids = [i for entries in ids.values() for i in entries]
    missing = [i for i in all_ids if not (CANNED_SRC / f"{i}.wav").is_file()]
    assert not missing, f"manifest ids without a committed WAV: {missing}"

    # 4. At startup (module import, fresh interpreter) the satellite reads the
    #    manifest in the configured canned dir and builds the ack
    #    random-selection set and the flat id -> path lookup for
    #    /play-canned/<id>. Asserts the globals its readers use (pick_ack,
    #    ack.py, http_server.py, warmup.py), not just the helper's output.
    startup = _startup_views(CANNED_SRC)
    assert startup["acks"] == [str(CANNED_SRC / f"{i}.wav") for i in ids["acks"]]
    assert startup["acks"], "ack random-selection set must be non-empty"
    assert set(startup["by_id"]) == set(all_ids)
    assert startup["by_id"]["tick"] == str(CANNED_SRC / "tick.wav")
    assert startup["by_id"]["boop"] == str(CANNED_SRC / "boop.wav")


def _startup_views(canned_dir: Path) -> dict:
    """Import `canned` in a fresh interpreter with RADIOBOX_CANNED_DIR set, the
    way the container starts, and return the module-level views it built."""
    probe = (
        "import json, canned\n"
        "print(json.dumps({"
        "'acks': [str(p) for p in canned._ACK_PATHS],"
        "'by_id': {k: str(v) for k, v in canned._CANNED_BY_ID.items()}}))\n"
    )
    env = {**os.environ, "RADIOBOX_CANNED_DIR": str(canned_dir),
           "PYTHONPATH": str(Path(canned.__file__).resolve().parent)}
    out = subprocess.run(
        [sys.executable, "-c", probe], env=env, capture_output=True,
        text=True, check=True, timeout=60,
    )
    return json.loads(out.stdout.strip().splitlines()[-1])
