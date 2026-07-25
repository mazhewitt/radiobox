"""Canned (pre-baked) voice-feedback phrases for the satellite.

Loads the canned manifest and dispatches the baked WAVs — the orchestrator's
canned results plus the local cues (late-boop, "I didn't catch that", ack
pool). Split out of ``wakeword.py``; behaviour is unchanged.
"""
from __future__ import annotations

import logging
import os
import random
import threading
import tomllib
from pathlib import Path

import audio_playback

LOG = logging.getLogger("radiobox.wakeword")


CANNED_DIR = Path(os.environ.get("RADIOBOX_CANNED_DIR", "/opt/radiobox/canned"))


def load_canned_manifest(canned_dir: Path = CANNED_DIR) -> dict[str, list[Path]]:
    """Load `manifest.toml` and resolve each phrase id to its WAV path.

    Sections (e.g. ``[acks]``, ``[markers]``) become keys mapped to lists of
    existing WAV paths. Missing WAVs trigger a WARN diagnostic and are
    skipped so the loop never crashes on a half-baked image.
    """
    manifest_path = canned_dir / "manifest.toml"
    try:
        with open(manifest_path, "rb") as f:
            data = tomllib.load(f)
    except FileNotFoundError:
        LOG.warning("canned manifest missing at %s; ack disabled", manifest_path)
        return {}
    except Exception as err:  # pragma: no cover - defensive
        LOG.warning("failed to parse canned manifest %s: %s", manifest_path, err)
        return {}

    out: dict[str, list[Path]] = {}
    for section, entries in data.items():
        if not isinstance(entries, dict):
            continue
        paths: list[Path] = []
        for phrase_id in entries:
            wav = canned_dir / f"{phrase_id}.wav"
            if wav.exists():
                paths.append(wav)
            else:
                LOG.warning("canned phrase %s missing at %s", phrase_id, wav)
        out[section] = paths
    return out


_CANNED_PHRASES = load_canned_manifest()
_ACK_PATHS = _CANNED_PHRASES.get("acks", [])


def _build_canned_by_id(canned_dir: Path = CANNED_DIR) -> dict[str, Path]:
    """Flat phrase-id → WAV path lookup, parallel to the section-keyed
    `_CANNED_PHRASES`. Used by the loopback `/play-canned/<id>` endpoint
    so the orchestrator can short-circuit Piper for canonical confirmation
    phrases (e.g. "Playing Radio 4." → `playing_radio_4`).
    """
    manifest_path = canned_dir / "manifest.toml"
    try:
        with open(manifest_path, "rb") as f:
            data = tomllib.load(f)
    except (FileNotFoundError, Exception):
        return {}
    flat: dict[str, Path] = {}
    for section, entries in data.items():
        if not isinstance(entries, dict):
            continue
        for phrase_id in entries:
            wav = canned_dir / f"{phrase_id}.wav"
            if wav.exists():
                flat[phrase_id] = wav
    return flat


_CANNED_BY_ID: dict[str, Path] = _build_canned_by_id()


def play_canned_by_id(phrase_id: str, request_epoch: int = 0) -> bool:
    """Dispatch a canned WAV by id to a background thread on the canned-ack
    sink. Returns True if the id resolved and a thread was spawned, False if
    the id is unknown. Does NOT block on playback — callers (the loopback
    `/play-canned/<id>` handler) must return 202 immediately.

    `request_epoch` is the originating turn's epoch; the playback thread
    re-checks it just before emitting audio so a turn superseded between the
    handler's gate and actual playback is skipped (belt to the handle-kill).
    """
    path = _CANNED_BY_ID.get(phrase_id)
    if path is None:
        return False
    threading.Thread(
        target=audio_playback._play_wav_blocking,
        args=(path,),
        kwargs={"track_result": True, "request_epoch": request_epoch},
        daemon=True,
        name=f"radiobox-canned-{phrase_id}",
    ).start()
    return True


def _select_ack_path() -> Path | None:
    """Uniform random pick over the loaded [acks] WAVs, or None if empty."""
    if not _ACK_PATHS:
        return None
    return random.choice(_ACK_PATHS)


_BOOP_MISSING_WARNED = False


def play_late_boop() -> None:
    """Play the late-boop "still listening?" cue (unified-barge-in).

    Fires on the no-speech bail branch — the user said the wake word but
    nothing followed. Non-blocking: spawns a background thread so the loop
    can re-arm the wake detector before the WAV drains.

    If the manifest has no `boop` entry, logs WARN once and returns —
    the no-speech bail proceeds without the cue rather than crash.
    """
    global _BOOP_MISSING_WARNED
    path = _CANNED_BY_ID.get("boop")
    if path is None:
        if not _BOOP_MISSING_WARNED:
            LOG.warning(
                "boop cue missing from canned manifest; "
                "no-speech bail will return to listening without audible cue"
            )
            _BOOP_MISSING_WARNED = True
        return
    threading.Thread(
        target=audio_playback._play_wav_blocking,
        args=(path,),
        daemon=True,
        name="radiobox-late-boop",
    ).start()


def late_boop_available() -> bool:
    """True iff the late-boop WAV is loadable. When False, the second VAD
    window is suppressed and the satellite POSTs `/listening/cancel`
    immediately on the first-window no-speech bail (per
    playback-intent-state-machine wake-word-loop spec).
    """
    return _CANNED_BY_ID.get("boop") is not None


_DIDNT_CATCH_THAT_MISSING_WARNED = False


def play_didnt_catch_that() -> None:
    """Play the "I didn't catch that" cue on a VAD double-bail
    (voice-reliability/02-vad-short-command-endpointing).

    Fires only from the after-boop second window's give-up branch — i.e.
    only ever reached in `alsa` mode (the second window itself is never
    opened in `fixture` mode, so this path is naturally silent there too,
    mirroring the boop's fixture-mode silence). Non-blocking, same
    failure-tolerance as the boop: a missing manifest entry logs WARN once
    and returns rather than crashing the loop.
    """
    global _DIDNT_CATCH_THAT_MISSING_WARNED
    path = _CANNED_BY_ID.get("i-didnt-catch-that")
    if path is None:
        if not _DIDNT_CATCH_THAT_MISSING_WARNED:
            LOG.warning(
                "i-didnt-catch-that cue missing from canned manifest; "
                "double no-speech bail will return to listening silently"
            )
            _DIDNT_CATCH_THAT_MISSING_WARNED = True
        return
    threading.Thread(
        target=audio_playback._play_wav_blocking,
        args=(path,),
        daemon=True,
        name="radiobox-didnt-catch-that",
    ).start()
