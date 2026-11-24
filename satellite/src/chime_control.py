"""Chime control surface (voice-timers §4.2/4.3, unified-barge-in).

Start/stop/duck/restore for the timer chime, plus the PipeWire backend. The
chime assets, state and the sounddevice/aplay backends live in ``chime``.
Split out of ``wakeword.py``; behaviour is unchanged.
"""
from __future__ import annotations

import logging
import subprocess
import threading
import time
from pathlib import Path

import numpy as np
import sounddevice as sd

import audio_playback
import chime

LOG = logging.getLogger("radiobox.wakeword")


def _play_chime_via_pwplay(path: Path, *, warmup_enabled: bool = False) -> dict:
    """§3.3 PipeWire chime path: play via pw-play as a graph client, tagged
    media.role=Notification (WirePlumber pins it to kitchen). Managed as a
    subprocess via `_chime_process` — the SAME slot the aplay backend uses — so
    stop_chime()/auto-silence kill it and attenuate_chime() silences it. Like
    the aplay backend, pw-play has no live volume control, so a barge-in duck
    degrades to silencing the remainder of the chime (acceptable: the user is
    mid-command)."""
    # wake-speaker-warmup: prepend the lead-in so the amp gate opens before the
    # first beep (this is the production chime path under PipeWire).
    play_path = path
    lead_tmp: Path | None = None
    if warmup_enabled:
        lead_tmp = chime._write_chime_with_lead_in(path)
        if lead_tmp is not None:
            play_path = lead_tmp
    command = audio_playback._pwplay_command(play_path)
    started = time.monotonic()
    try:
        proc = subprocess.Popen(
            command,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )
    except FileNotFoundError as err:
        LOG.warning("chime pw-play launch failed: %s", err)
        if lead_tmp is not None:
            lead_tmp.unlink(missing_ok=True)
        return {"completed": False, "interrupted": False, "played_ms": 0,
                "error": "pwplay_unavailable"}

    with chime._chime_lock:
        if chime._chime_process is not None and chime._chime_process.poll() is None:
            chime._chime_process.kill()
        chime._chime_process = proc

    interrupted = False
    timed_out = False
    try:
        proc.wait(timeout=chime.CHIME_AUTO_SILENCE_S)
    except subprocess.TimeoutExpired:
        LOG.warning("chime auto-silence after %ds; killing playback", chime.CHIME_AUTO_SILENCE_S)
        proc.kill()
        proc.wait()
        timed_out = True
    finally:
        with chime._chime_lock:
            if chime._chime_process is proc:
                chime._chime_process = None
        if lead_tmp is not None:
            lead_tmp.unlink(missing_ok=True)

    played_ms = int((time.monotonic() - started) * 1000)
    rc = proc.returncode
    if rc is not None and rc < 0:
        interrupted = True

    return {
        "completed": (not interrupted) and (not timed_out),
        "interrupted": interrupted,
        "auto_silenced": timed_out,
        "played_ms": played_ms,
    }


def play_chime_blocking(wav_file: str, *, warmup_enabled: bool = False) -> dict:
    """Play `wav_file` from CHIME_DIR.

    Blocks until the WAV ends, the auto-silence timeout (60s) elapses, or
    a parallel call to :func:`stop_chime` interrupts playback. Returns a
    diagnostic dict mirroring the orchestrator's ``ChimeStartResponse``
    contract (see ``crates/radiobox-orchestrator/src/satellite_client.rs``).

    Tries PortAudio (via sounddevice) first to match the canned-ack
    working path; falls back to ``aplay -D $CHIME_DEVICE`` if PortAudio
    fails to open or play. The PortAudio path bypasses the ALSA dmix
    layer, so concurrent radio (mpv via dmix) on the same hardware
    output may compete on USB-exclusive devices — acceptable trade-off
    while the dmix issue is investigated separately.
    """
    path = chime._resolve_chime_path(wav_file)
    if path is None:
        LOG.warning("chime wav %r not found in %s", wav_file, chime.CHIME_DIR)
        return {"completed": False, "interrupted": False, "played_ms": 0,
                "error": "chime_wav_not_found"}

    # §3.3 PipeWire cutover: under the engine, pw-play is the only backend (the
    # card is owned by PipeWire; sounddevice/aplay can't open it).
    if audio_playback.PIPEWIRE_MODE:
        return _play_chime_via_pwplay(path, warmup_enabled=warmup_enabled)

    sd_result = chime._play_chime_via_sounddevice(path, warmup_enabled=warmup_enabled)
    if sd_result is not None:
        return sd_result
    return chime._play_chime_via_aplay(path, warmup_enabled=warmup_enabled)


def _scale_int16(arr: np.ndarray, delta_db: float) -> np.ndarray:
    """Return arr scaled by 10**(-delta_db/20). Clipped to int16 range."""
    if delta_db <= 0.0:
        return arr
    factor = 10.0 ** (-delta_db / 20.0)
    scaled = arr.astype(np.float32) * factor
    return np.clip(scaled, -32768, 32767).astype(np.int16)


def _begin_sd_replay() -> threading.Event:
    """Mark (caller holds chime._chime_lock) that the in-flight sounddevice
    chime is about to be stopped and replayed, so the playing thread follows
    the replay instead of clearing the chime state. The caller sets the
    returned event once its sd.play has been issued or has failed."""
    started = threading.Event()
    chime._chime_sd_replay_started = started
    chime._chime_sd_replay_gen += 1
    return started


def attenuate_chime(delta_db: float) -> bool:
    """Attenuate the in-flight chime by `delta_db` dB (unified-barge-in).

    Backend-aware:
    - sounddevice backend: stop current playback, replay same PCM scaled
      down by `delta_db`. Best-effort attenuation (a brief restart blip
      is audible but acceptable while the user is mid-wake).
    - aplay backend: aplay has no live volume control, so "attenuate"
      degrades to silencing the chime entirely for the remainder of the
      WAV. This is the right behaviour on UTM where mic+speaker share a
      device — the chime would drown the captured command otherwise.

    Returns True if a chime was active and attenuated (or silenced as
    the aplay-fallback equivalent), False if no chime is playing.

    Hardware-AEC routing on the XVF3800 (Slice 9) will eventually let
    the chime keep playing at a real attenuation level via the
    sounddevice path.
    """
    with chime._chime_lock:
        sd_active = (
            chime._chime_sd_active
            and chime._chime_sd_arr is not None
            and chime._chime_sd_rate is not None
        )
        aplay_active = (
            chime._chime_process is not None and chime._chime_process.poll() is None
        )
        if not sd_active and not aplay_active:
            return False
        if sd_active:
            arr = chime._chime_sd_arr
            rate = chime._chime_sd_rate
            chime._chime_sd_attenuation_db = float(delta_db)
            replay_started = _begin_sd_replay()
    if sd_active:
        try:
            sd.stop()
            scaled = _scale_int16(arr, float(delta_db))
            sd.play(scaled, samplerate=rate)
            return True
        except Exception as err:
            LOG.warning("chime attenuate sounddevice replay failed: %s", err)
            # Fall through to stop_chime() as a degraded duck.
        finally:
            replay_started.set()
    # aplay backend (or sd replay failure): silence the chime for the
    # rest of its run. The orchestrator's restore_after_listen will be a
    # no-op for this case (chime is no longer active).
    LOG.info("chime attenuate via stop (aplay backend has no live volume)")
    stop_chime()
    return True


def restore_chime() -> bool:
    """Restore the in-flight chime to full volume (unified-barge-in).

    Sounddevice backend: stops the attenuated playback and replays the
    original PCM at full volume.

    Aplay / pw-play (PIPEWIRE_MODE) backend: always a no-op returning False.
    The subprocess was killed by `attenuate_chime` and neither aplay nor
    pw-play can seek, so "restoring" would mean restarting from the beginning
    — a worse UX than letting the chime end early. (The orchestrator's
    restore-after-listen will see False here even though the duck succeeded;
    that's an expected telemetry no-op, not a failure.)

    Returns True if a chime was restored to full volume, False otherwise.
    """
    with chime._chime_lock:
        if (
            not chime._chime_sd_active
            or chime._chime_sd_arr is None
            or chime._chime_sd_rate is None
        ):
            return False
        if chime._chime_sd_attenuation_db <= 0.0:
            return False
        arr = chime._chime_sd_arr
        rate = chime._chime_sd_rate
        chime._chime_sd_attenuation_db = 0.0
        replay_started = _begin_sd_replay()
    try:
        sd.stop()
        sd.play(arr, samplerate=rate)
    except Exception as err:
        LOG.warning("chime restore replay failed: %s", err)
        return False
    finally:
        replay_started.set()
    return True


def stop_chime() -> bool:
    """Interrupt any in-flight chime playback (either backend). Returns
    True if a chime was actually running and got stopped; False if no
    chime was active."""
    with chime._chime_lock:
        sd_active = chime._chime_sd_active
        proc = chime._chime_process

    if sd_active:
        with chime._chime_lock:
            chime._chime_sd_interrupted = True
        sd.stop()
        return True

    if proc is not None and proc.poll() is None:
        proc.kill()
        return True
    return False
