"""Low-level voice-feedback playback for the satellite.

Owns the playback backends (pw-play / aplay / sounddevice), the killable
RESULT playback slot, and the conversation-epoch mirror that gates it. Split
out of ``wakeword.py``; behaviour is unchanged.
"""
from __future__ import annotations

import logging
import os
import subprocess
import threading
import wave
from pathlib import Path

import numpy as np
import sounddevice as sd

LOG = logging.getLogger("radiobox.wakeword")

ACK_DEVICE = os.environ.get("RADIOBOX_ACK_DEVICE")


# pipewire-airplay-zones §3.3 producer cutover. When the PipeWire engine owns
# the card (pipewire_enabled), every voice-feedback cue (canned ack, tick,
# late-boop, timer chime) plays as a PipeWire client via `pw-play` instead of
# the ALSA `aplay`/sounddevice paths. Each stream is tagged
# `media.role=Notification` so the WirePlumber always-kitchen rule pins it to
# the `kitchen` sink — voice feedback must never follow content onto the Onkyo.
# Selected by RADIOBOX_AUDIO_OUT (env_rendering emits `pipewire` when
# pipewire_enabled, else `alsa`/`null` — the rollback path). pw-play reaches the
# engine via the shared socket the Quadlet mounts (PIPEWIRE_RUNTIME_DIR/
# PULSE_SERVER); the legacy ALSA paths stay for the pipewire_enabled=false gate.
AUDIO_OUT = os.environ.get("RADIOBOX_AUDIO_OUT", "alsa").strip().lower()
PIPEWIRE_MODE = AUDIO_OUT == "pipewire"


def _pwplay_command(path: Path, *, volume: float | None = None) -> list[str]:
    """pw-play argv for a voice-feedback WAV. `--media-role=Notification` is the
    property the WirePlumber rule matches to pin the stream to the kitchen sink.
    `volume` (linear 0.0–1.0) is unused today but kept for a future live-duck."""
    cmd = ["pw-play", "--media-role=Notification"]
    if volume is not None:
        cmd.append(f"--volume={volume}")
    cmd.append(str(path))
    return cmd


# --- Conversation epoch mirror (reify-conversation-entity) ---------------
# The orchestrator's `Conversation` owns the per-turn epoch (the
# override/liveness axis: a higher epoch supersedes a lower one). It is
# minted at `/listening/start` and echoed down to us; we mirror the LATEST
# active epoch here so the loopback `/play-canned/<id>` handler — which runs
# on the HTTP server thread, NOT the capture loop — can drop a result whose
# turn has already been superseded, without a round-trip. `0` means "no
# epoch yet" (boot, or an old orchestrator that doesn't send one) and never
# gates. The capture loop sets this synchronously on every `/listening/start`
# response, so it is always the newest turn's epoch.
_epoch_lock = threading.Lock()
_active_epoch: int = 0


# In-flight RESULT (canned-ack) playback handle, generalising the chime's
# `_chime_process` slot to result audio so a superseding wake can stop a
# stale turn's answer mid-playback (reify-conversation-entity, "at most one
# response reaches the speaker"). Two backends to cover: a subprocess
# (pw-play / aplay) tracked as a `Popen`, and the sounddevice path tracked
# by a flag (interrupted via `sd.stop()`). Cue playback (boop/tick/ack) does
# NOT register here — only `play_canned_by_id` result audio is killable, so a
# supersede never silences a cue and a cue never silences a result.
_result_lock = threading.Lock()
_result_process: subprocess.Popen | None = None
_result_sd_active: bool = False


class _ResultSuperseded(Exception):
    """Raised internally when tracked RESULT playback was killed by a
    superseding wake, so the backend fallback ladder stops instead of
    replaying the (now-stale) result on the next backend."""


def _run_playback_command(command, *, track_result: bool) -> None:
    """Run a playback subprocess. Untracked (cues): `subprocess.run` with
    `check=True` — a non-zero exit raises `CalledProcessError` so the caller
    falls through to the next backend, exactly as before. Tracked (results):
    a `Popen` registered in the result slot (killing any prior result) so a
    superseding wake can stop it; a kill (negative returncode) raises
    `_ResultSuperseded` to halt the ladder, a positive exit raises
    `CalledProcessError` to fall through."""
    if not track_result:
        subprocess.run(
            command, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE
        )
        return
    global _result_process
    # Spawn AND register under the lock so a concurrent stop_result_playback()
    # (from a superseding wake) cannot slip between Popen and registration and
    # leave this process unkillable. Popen is a fast fork/exec; holding the
    # lock across it only briefly blocks a racing stop, which then sees the
    # registered proc and kills it.
    with _result_lock:
        if _result_process is not None and _result_process.poll() is None:
            _result_process.kill()
        proc = subprocess.Popen(
            command, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE
        )
        _result_process = proc
    try:
        proc.wait()
    finally:
        with _result_lock:
            if _result_process is proc:
                _result_process = None
    rc = proc.returncode
    if rc is not None and rc < 0:
        raise _ResultSuperseded()
    if rc:
        raise subprocess.CalledProcessError(rc, command)


def _device_default_samplerate() -> int | None:
    """Best-effort lookup of PortAudio's default output device samplerate.
    Returns None if the device can't be queried (no default device, no
    PortAudio backend, etc.) — callers should then attempt the WAV's
    native rate and accept any "Invalid sample rate" failure."""
    try:
        idx = sd.default.device[1]
        if idx is None or idx == -1:
            return None
        info = sd.query_devices(idx)
        rate = info.get("default_samplerate")
        if rate is None:
            return None
        return int(rate)
    except Exception:
        return None


def _resample_to_int16(arr: np.ndarray, src_rate: int, target_rate: int) -> np.ndarray:
    """Linear-interpolation resample of int16 PCM samples. Used to bridge
    the gap between WAV-file native rates (typically 16 kHz / 22 kHz from
    the Piper voice) and the C50 USB DAC's PortAudio-default 48 kHz —
    PortAudio's `OutputStream` does not auto-resample and refuses to open
    when the requested rate isn't supported (`PaErrorCode -9997`).

    Linear interpolation is adequate for chime/TTS use cases. Audio
    quality is dominated by the source sample rate, not the resampler.
    """
    if src_rate == target_rate:
        return arr
    ratio = target_rate / src_rate
    new_len = max(1, int(round(len(arr) * ratio)))
    src_indices = np.arange(len(arr), dtype=np.float64)
    new_indices = np.linspace(0, len(arr) - 1, new_len, dtype=np.float64)
    resampled = np.interp(new_indices, src_indices, arr.astype(np.float32))
    return np.clip(resampled, -32768, 32767).astype(np.int16)


def _play_wav_blocking(
    path: Path, *, track_result: bool = False, request_epoch: int = 0
) -> None:
    # `track_result=True` (result/canned-ack playback) registers the active
    # backend in the killable result slot so a superseding wake stops it
    # mid-playback; cues leave it False and behave byte-for-byte as before.
    global _result_sd_active
    try:
        # Pre-play gate: re-check the epoch at the moment we are about to
        # produce audio (this runs on the playback daemon thread, spawned
        # AFTER the HTTP handler's gate). A wake that superseded this result
        # between the handler check and here advanced the active epoch — skip
        # it before a single sample is emitted, rather than relying solely on
        # the mid-playback handle kill. Closes the gate→spawn→play race.
        if request_epoch > 0 and request_epoch < get_active_epoch():
            raise _ResultSuperseded()
        # §3.3 PipeWire cutover: play as a graph client via pw-play, tagged
        # media.role=Notification (pinned to kitchen by WirePlumber). No
        # ALSA/dmix fallback chain here — under PipeWire the engine owns the
        # card and the legacy paths can't open it. Best-effort.
        if PIPEWIRE_MODE:
            try:
                _run_playback_command(_pwplay_command(path), track_result=track_result)
            except (FileNotFoundError, subprocess.CalledProcessError) as err:
                LOG.warning("voice-feedback pw-play failed: %s", err)
            return

        # When RADIOBOX_ACK_DEVICE is set, prefer aplay with the explicit
        # ALSA alias (typically a dmix-backed PCM that can mix with the
        # resolver's mpv stream). Sounddevice's default-device path can
        # "succeed" without actually emitting audio when mpv is concurrently
        # holding a single-stream PCM (UTM evidence, 2026-05-12). The Pi
        # production path uses plug_XVF3800 here and works either way.
        if ACK_DEVICE:
            command = ["aplay", "-q", "-D", ACK_DEVICE, str(path)]
            try:
                _run_playback_command(command, track_result=track_result)
                return
            except (FileNotFoundError, subprocess.CalledProcessError) as err:
                LOG.warning("canned-ack aplay (-D %s) failed: %s", ACK_DEVICE, err)
                # Fall through to sounddevice as a last resort.

        try:
            with wave.open(str(path), "rb") as wf:
                frames = wf.readframes(wf.getnframes())
                arr = np.frombuffer(frames, dtype=np.int16)
                wav_rate = wf.getframerate()
            # Match the device's native sample rate (see chime path for
            # rationale). Without this, PortAudio refuses to open the C50's
            # 48 kHz stream when the WAV is 16 kHz / 22 kHz.
            device_rate = _device_default_samplerate()
            play_arr = arr
            play_rate = wav_rate
            if device_rate and device_rate != wav_rate:
                play_arr = _resample_to_int16(arr, wav_rate, device_rate)
                play_rate = device_rate
            if track_result:
                with _result_lock:
                    _result_sd_active = True
            sd.play(play_arr, samplerate=play_rate)
            sd.wait()
            if track_result:
                # `stop_result_playback` clears the flag when it interrupts
                # us via `sd.stop()`; a cleared flag here means superseded —
                # do not fall through to the aplay backend (which would
                # replay the stale result).
                with _result_lock:
                    superseded = not _result_sd_active
                    _result_sd_active = False
                if superseded:
                    raise _ResultSuperseded()
            return
        except _ResultSuperseded:
            raise
        except Exception as err:
            LOG.warning("canned-ack playback via sounddevice failed: %s", err)

        # Final fallback: aplay with no -D (use ALSA default).
        command = ["aplay", "-q", str(path)]
        try:
            _run_playback_command(command, track_result=track_result)
        except (FileNotFoundError, subprocess.CalledProcessError) as err:
            LOG.warning("canned-ack aplay (default) fallback failed: %s", err)
    except _ResultSuperseded:
        LOG.info("result playback superseded by a newer turn; stopped")


def stop_result_playback() -> bool:
    """Stop any in-flight result (canned-ack) playback. Best-effort and
    idempotent — a no-op when nothing is playing. Returns True if it
    actually interrupted something. Called when a superseding wake advances
    the active epoch (the stale turn's answer must not play over the new
    turn) and when a fresh result starts."""
    global _result_process, _result_sd_active
    stopped = False
    with _result_lock:
        if _result_process is not None and _result_process.poll() is None:
            _result_process.kill()
            stopped = True
        _result_process = None
        if _result_sd_active:
            try:
                sd.stop()
                stopped = True
            except Exception as err:  # pragma: no cover - backend-specific
                LOG.debug("sd.stop during result-supersede failed: %s", err)
            _result_sd_active = False
    return stopped


def set_active_epoch(epoch: int) -> None:
    """Record the latest per-turn epoch pushed down from `/listening/start`.
    When the epoch ADVANCES (a new turn supersedes the prior one), stop any
    still-playing result from the superseded turn."""
    global _active_epoch
    with _epoch_lock:
        advanced = epoch > _active_epoch
        _active_epoch = epoch
    if advanced:
        stop_result_playback()


def get_active_epoch() -> int:
    """The latest active epoch the satellite has mirrored (0 = none yet)."""
    with _epoch_lock:
        return _active_epoch
