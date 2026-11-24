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
import wave
from pathlib import Path

import numpy as np

import audio_playback

LOG = logging.getLogger("radiobox.wakeword")


CANNED_DIR = Path(os.environ.get("RADIOBOX_CANNED_DIR", "/opt/radiobox/canned"))


def _load_manifest_views(
    canned_dir: Path = CANNED_DIR,
) -> tuple[dict[str, list[Path]], dict[str, Path]]:
    """Parse `manifest.toml` ONCE and derive both views from that one parse:

    - sections: ``[acks]``, ``[markers]`` … → list of existing WAV paths
      (missing WAVs trigger a WARN diagnostic and are skipped so the loop never
      crashes on a half-baked image);
    - by-id: flat phrase-id → WAV path (existing WAVs only), used by the
      loopback `/play-canned/<id>` endpoint so the orchestrator can
      short-circuit Piper for canonical confirmation phrases (e.g.
      "Playing Radio 4." → `playing_radio_4`).

    A missing, undecodable or empty manifest yields ``({}, {})`` with a WARN.
    """
    manifest_path = canned_dir / "manifest.toml"
    try:
        with open(manifest_path, "rb") as f:
            data = tomllib.load(f)
    except FileNotFoundError:
        LOG.warning("canned manifest missing at %s; ack disabled", manifest_path)
        return {}, {}
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as err:
        LOG.warning("failed to parse canned manifest %s: %s", manifest_path, err)
        return {}, {}
    if not data:
        LOG.warning("canned manifest empty at %s; ack disabled", manifest_path)
        return {}, {}

    sections: dict[str, list[Path]] = {}
    by_id: dict[str, Path] = {}
    for section, entries in data.items():
        if not isinstance(entries, dict):
            continue
        paths: list[Path] = []
        for phrase_id in entries:
            wav = canned_dir / f"{phrase_id}.wav"
            if wav.exists():
                paths.append(wav)
                by_id[phrase_id] = wav
            else:
                LOG.warning("canned phrase %s missing at %s", phrase_id, wav)
        sections[section] = paths
    return sections, by_id


def load_canned_manifest(canned_dir: Path = CANNED_DIR) -> dict[str, list[Path]]:
    """Section-keyed view of `manifest.toml` (see `_load_manifest_views`)."""
    return _load_manifest_views(canned_dir)[0]


_CANNED_PHRASES, _CANNED_BY_ID = _load_manifest_views()
_ACK_PATHS = _CANNED_PHRASES.get("acks", [])


# Cues whose absence gets a bespoke WARN (logged once per phrase id) instead
# of the generic one. Keyed by phrase id; see `play_cue`.
_CUE_MISSING_MESSAGES: dict[str, str] = {
    "boop": (
        "boop cue missing from canned manifest; "
        "no-speech bail will return to listening without audible cue"
    ),
    "i-didnt-catch-that": (
        "i-didnt-catch-that cue missing from canned manifest; "
        "double no-speech bail will return to listening silently"
    ),
}
_CUE_MISSING_WARNED: set[str] = set()


def _play_cue_scaled_blocking(path: Path, volume_db: float) -> None:
    """Play a cue WAV with optional dB gain applied to the PCM.

    `volume_db` is a dB gain in the standard convention: positive louder,
    negative quieter, 0 = baked level. At 0 we hand the file straight to
    `_play_wav_blocking` (same aplay/sounddevice fallback as canned-ack).
    Otherwise we scale int16 samples in-process and play a temp WAV
    through the same chain so the ALSA sink selection stays identical.
    Positive gain past the baked headroom (baked is already -3 dB vs the
    boop) will clip at int16 full scale. Failures log
    `<phrase>.playback_failed` at WARN and never raise.
    """
    try:
        if abs(volume_db) < 1e-6:
            audio_playback._play_wav_blocking(path)
            return
        import tempfile
        with wave.open(str(path), "rb") as wf:
            n = wf.getnframes()
            rate = wf.getframerate()
            ch = wf.getnchannels()
            samp = wf.getsampwidth()
            raw = wf.readframes(n)
        scale = 10.0 ** (volume_db / 20.0)
        arr = (np.frombuffer(raw, dtype=np.int16).astype(np.float64) * scale)
        scaled = np.clip(arr, -32768, 32767).astype(np.int16)
        with tempfile.NamedTemporaryFile(suffix=".wav", delete=False) as f:
            tmp_path = Path(f.name)
        try:
            with wave.open(str(tmp_path), "wb") as wf:
                wf.setnchannels(ch)
                wf.setsampwidth(samp)
                wf.setframerate(rate)
                wf.writeframes(scaled.tobytes())
            audio_playback._play_wav_blocking(tmp_path)
        finally:
            try:
                tmp_path.unlink()
            except OSError:
                pass
    except Exception as err:
        LOG.warning("%s.playback_failed err=%s", path.stem, err)


def cue_available(phrase_id: str) -> bool:
    """True iff `phrase_id` resolved to a WAV in the canned manifest."""
    return _CANNED_BY_ID.get(phrase_id) is not None


def warn_cue_missing_once(phrase_id: str) -> None:
    """Log the missing-cue WARN for `phrase_id` at most once per process."""
    if phrase_id in _CUE_MISSING_WARNED:
        return
    LOG.warning(
        _CUE_MISSING_MESSAGES.get(
            phrase_id, f"{phrase_id} cue missing from canned manifest"
        )
    )
    _CUE_MISSING_WARNED.add(phrase_id)


def play_cue(
    phrase_id: str,
    *,
    volume_db: float | None = None,
    request_epoch: int | None = None,
    warn_if_missing: bool = True,
    thread_name: str | None = None,
    after: threading.Event | None = None,
) -> bool:
    """Dispatch a canned WAV by id to a background daemon thread. Never
    blocks on playback. Returns True if the id resolved and a thread was
    spawned, False if the id is unknown (logging WARN once per id unless
    `warn_if_missing=False`).

    - `volume_db` given → played through `_play_cue_scaled_blocking`
      (dB gain + `<phrase>.playback_failed` WARN on failure).
    - `request_epoch` given → result playback: handle-tracked
      (`track_result=True`) with the originating turn's epoch re-checked just
      before audio is emitted (belt to the handle-kill).
    - `after` given → the thread first waits (bounded by
      `_AFTER_WAIT_MAX_S`) for that Event, e.g. a deferred ack still playing,
      so this cue plays after it rather than over it.
    """
    path = _CANNED_BY_ID.get(phrase_id)
    if path is None:
        if warn_if_missing:
            warn_cue_missing_once(phrase_id)
        return False
    if volume_db is not None:
        target, args, kwargs = _play_cue_scaled_blocking, (path, volume_db), {}
    else:
        target, args, kwargs = audio_playback._play_wav_blocking, (path,), {}
        if request_epoch is not None:
            kwargs = {"track_result": True, "request_epoch": request_epoch}
    if after is not None:
        target, args, kwargs = _play_after, (after, target, args, kwargs), {}
    threading.Thread(
        target=target,
        args=args,
        kwargs=kwargs,
        daemon=True,
        name=thread_name or f"radiobox-cue-{phrase_id}",
    ).start()
    return True


# Upper bound on waiting for a preceding cue: an ack WAV is ~1-2 s, so this
# only matters if its player hangs — the result still plays, just late.
_AFTER_WAIT_MAX_S = 10.0


def _play_after(after: threading.Event, target, args, kwargs) -> None:
    after.wait(timeout=_AFTER_WAIT_MAX_S)
    target(*args, **kwargs)


def play_canned_by_id(
    phrase_id: str,
    request_epoch: int = 0,
    after: threading.Event | None = None,
) -> bool:
    """Dispatch a canned WAV by id to a background thread on the canned-ack
    sink. Returns True if the id resolved and a thread was spawned, False if
    the id is unknown. Does NOT block on playback — callers (the loopback
    `/play-canned/<id>` handler) must return 202 immediately.

    `request_epoch` is the originating turn's epoch; the playback thread
    re-checks it just before emitting audio so a turn superseded between the
    handler's gate and actual playback is skipped (belt to the handle-kill).
    `after`: an Event (the playing deferred ack's done) to wait for first;
    the epoch re-check still runs after the wait.
    """
    return play_cue(
        phrase_id,
        request_epoch=request_epoch,
        warn_if_missing=False,
        thread_name=f"radiobox-canned-{phrase_id}",
        after=after,
    )


def _select_ack_path() -> Path | None:
    """Uniform random pick over the loaded [acks] WAVs, or None if empty."""
    if not _ACK_PATHS:
        return None
    return random.choice(_ACK_PATHS)


def play_late_boop() -> None:
    """Play the late-boop "still listening?" cue (unified-barge-in).

    Fires on the no-speech bail branch — the user said the wake word but
    nothing followed. Non-blocking: spawns a background thread so the loop
    can re-arm the wake detector before the WAV drains.

    If the manifest has no `boop` entry, logs WARN once and returns —
    the no-speech bail proceeds without the cue rather than crash.
    """
    play_cue("boop", thread_name="radiobox-late-boop")


def late_boop_available() -> bool:
    """True iff the late-boop WAV is loadable. When False, the second VAD
    window is suppressed and the satellite POSTs `/listening/cancel`
    immediately on the first-window no-speech bail (per
    playback-intent-state-machine wake-word-loop spec).
    """
    return cue_available("boop")


def play_didnt_catch_that() -> None:
    """Play the "I didn't catch that" cue on a VAD double-bail
    (voice-reliability/02-vad-short-command-endpointing), or to retract a
    deferred ack the turn did not keep (deferred-ack-then-silence/01).

    Fires from the after-boop second window's give-up branch and from the
    ack retraction in `dispatch._settle_unkept_ack` — both only ever reached
    in `alsa` mode (the second window is never opened in `fixture` mode and
    the retraction is gated to `alsa`, so this path is silent there,
    mirroring the boop's fixture-mode silence). Non-blocking, same
    failure-tolerance as the boop: a missing manifest entry logs WARN once
    and returns rather than crashing the loop.
    """
    play_cue("i-didnt-catch-that", thread_name="radiobox-didnt-catch-that")
