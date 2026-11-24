"""wakeword-packaging: the boop cue ships in the image at the canned runtime
path, and the canned directory constant is importable and overridable.

The boop test is a static proxy only (no image is built or run): the
Containerfile COPYs sounds/canned/ to /opt/radiobox/canned/, the build-context
ignore file keeps boop.wav, the manifest registers boop under [cues], and the
committed WAV is mono 16-bit PCM under 32 KiB, read from local disk with no
network. It does not prove the file is present inside a running container.
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tomllib
import wave
from pathlib import Path

import canned

REPO = Path(__file__).resolve().parents[2]
CANNED_SRC = REPO / "sounds" / "canned"
CONTAINERFILE = REPO / "satellite" / "Containerfile"
IGNORE = REPO / ".containerignore"
RUNTIME_DIR = "/opt/radiobox/canned"


def _ignored(rel: str, pat: str) -> bool:
    pat = pat.rstrip("/")
    rx = "".join("[^/]*" if c == "*" else re.escape(c) for c in pat)
    return re.fullmatch(rx + r"(/.*)?", rel) is not None


def _import_canned(env_dir: str | None) -> dict:
    """Import `canned` in a fresh interpreter, with or without
    RADIOBOX_CANNED_DIR, and report its CANNED_DIR and boop lookup."""
    probe = (
        "import json, canned\n"
        "print(json.dumps({'dir': str(canned.CANNED_DIR),"
        "'boop': str(canned._CANNED_BY_ID.get('boop')),"
        "'cues': [str(p) for p in canned.load_canned_manifest(canned.CANNED_DIR).get('cues', [])]}))\n"
    )
    env = {k: v for k, v in os.environ.items() if k != "RADIOBOX_CANNED_DIR"}
    env["PYTHONPATH"] = str(Path(canned.__file__).resolve().parent)
    if env_dir is not None:
        env["RADIOBOX_CANNED_DIR"] = env_dir
    out = subprocess.run(
        [sys.executable, "-c", probe], env=env, capture_output=True,
        text=True, check=True, timeout=60,
    )
    return json.loads(out.stdout.strip().splitlines()[-1])


def test_boop_cue_ships_at_canned_runtime_path_as_small_mono_pcm_wav():
    # The image copies the canned directory to the runtime path...
    text = CONTAINERFILE.read_text()
    m = re.search(r"^COPY\s+sounds/canned/\s+(\S+)\s*$", text, re.M)
    assert m, "Containerfile must COPY sounds/canned/ into the image"
    assert m.group(1).rstrip("/") == RUNTIME_DIR
    # ...and the build context keeps boop.wav and the manifest.
    patterns = [
        l.strip() for l in IGNORE.read_text().splitlines()
        if l.strip() and not l.startswith("#")
    ]
    for rel in ("sounds/canned/boop.wav", "sounds/canned/manifest.toml"):
        for pat in patterns:
            assert not _ignored(rel, pat), (rel, pat)

    # boop is registered under [cues] of the manifest that ships.
    manifest = tomllib.loads((CANNED_SRC / "manifest.toml").read_text())
    assert "boop" in manifest["cues"]

    # The file is a valid mono 16-bit PCM WAV under 32 KiB.
    boop = CANNED_SRC / "boop.wav"
    assert boop.is_file()
    assert boop.stat().st_size < 32 * 1024
    with wave.open(str(boop), "rb") as w:
        assert w.getcomptype() == "NONE"
        assert w.getnchannels() == 1
        assert w.getsampwidth() == 2
        assert w.getnframes() > 0

    # Accessed from local disk via the loader (no network): the satellite
    # resolves boop to a file inside the canned dir it was pointed at.
    views = _import_canned(str(CANNED_SRC))
    assert views["boop"] == str(CANNED_SRC / "boop.wav")


# spec: wakeword-packaging/canned-cue-directory-constant-is-importable-for-tests
def test_canned_dir_constant_defaults_to_runtime_path_and_is_overridable():
    # Default: the production runtime path.
    default = _import_canned(None)
    assert default["dir"] == RUNTIME_DIR

    # Override via RADIOBOX_CANNED_DIR, pointed at the repo fixture dir: the
    # manifest loaders resolve the boop cue without the production image.
    fixture = _import_canned(str(CANNED_SRC))
    assert fixture["dir"] == str(CANNED_SRC)
    assert fixture["boop"] == str(CANNED_SRC / "boop.wav")
    assert str(CANNED_SRC / "boop.wav") in fixture["cues"]

    # In-process: the constant is exposed and the loaders accept a fixture dir.
    assert isinstance(canned.CANNED_DIR, Path)
    cues = canned.load_canned_manifest(CANNED_SRC)["cues"]
    assert CANNED_SRC / "boop.wav" in cues
