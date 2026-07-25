"""Radiobox on-device wake-word service.

Captures audio from ALSA (or a fixture WAV), runs OpenWakeWord against the
stream, and on detection POSTs a fixed-window utterance WAV to the orchestrator
``/listen`` endpoint. Configuration is read from the environment; see the
``wakeword-packaging`` spec for the canonical variable list.
"""
from __future__ import annotations

import io
import json
import logging
import math
import os
import queue
import random
import socket
import subprocess
import sys
import tempfile
import threading
import urllib.parse
import time
import tomllib
import wave
from collections import deque
from dataclasses import dataclass, asdict
from pathlib import Path
from typing import Iterator

import numpy as np
import requests
import sounddevice as sd
from openwakeword.model import Model

import ack
import audio_playback
import canned
import chime
import chime_control
import capture
import vad_capture
import wake_turn
import windows
import config
import dispatch
import follow_up
import health
import http_server
import warmup
import wake_clips
from pysilero_vad import SileroVoiceActivityDetector

try:
    from span import new_turn_id, set_turn_id, span as trace_span
except ImportError:
    from src.span import new_turn_id, set_turn_id, span as trace_span

try:
    from turn_policy import (
        ActionKind,
        FirstWindowFacts,
        SecondWindowFacts,
        WavSource,
        decide_after_first_window,
        decide_after_second_window,
    )
except ImportError:
    from src.turn_policy import (
        ActionKind,
        FirstWindowFacts,
        SecondWindowFacts,
        WavSource,
        decide_after_first_window,
        decide_after_second_window,
    )

LOG = logging.getLogger("radiobox.wakeword")


def run_loop(cfg: config.Config) -> None:
    LOG.info(
        "starting detector model=%s confidence=%.2f capture_ms=%d "
        "vad_tail_ms=%d vad_no_speech_ms=%d input=%s",
        cfg.model_name,
        cfg.confidence,
        cfg.capture_ms,
        cfg.vad_tail_ms,
        cfg.vad_no_speech_ms,
        cfg.input_mode,
    )
    # detector-config-hardening: only pass the extra constructor kwargs when
    # the corresponding knob is set, so the default call stays byte-identical
    # to today's bare `Model(wakeword_models=[cfg.model_name])`.
    _model_kwargs: dict = {"wakeword_models": [cfg.model_name]}
    if cfg.wake_detector_vad_threshold > 0:
        _model_kwargs["vad_threshold"] = cfg.wake_detector_vad_threshold
    if cfg.wake_speex_ns:
        _model_kwargs["enable_speex_noise_suppression"] = True
    try:
        model = Model(**_model_kwargs)
    except Exception as err:
        # Enable-before-image-rebuild guard: RADIOBOX_WAKE_SPEEX_NS can be
        # flipped on per-host before the satellite image actually ships
        # speexdsp-ns (see pyproject.toml's Linux-only marker). Rather than
        # crash-loop the container, fall back to construction without the
        # speex kwarg and keep detecting wakes.
        if "enable_speex_noise_suppression" in _model_kwargs:
            LOG.warning(
                "speex noise suppression unavailable — image missing "
                "speexdsp-ns; continuing without it (err=%s)",
                err,
            )
            del _model_kwargs["enable_speex_noise_suppression"]
            model = Model(**_model_kwargs)
        else:
            raise
    # wake-clip-corpus: spool every wake's audio locally and ship it to the
    # NAS receiver, building the labelled corpus for wake-model evaluation.
    # None when RADIOBOX_WAKE_CLIPS_DIR is unset (dev VMs, no NAS).
    clip_spool = wake_clips.from_env()
    vad = SileroVoiceActivityDetector()
    # Warm the ONNX session so the first wake event isn't penalised by cold load.
    vad.process_array(np.zeros(capture.VAD_CHUNK_SAMPLES, dtype=np.float32))
    vad.reset()
    # voice-reliability/02-vad-short-command-endpointing: a SEPARATE,
    # reused probe instance for `preroll_tail_has_speech` — constructing a
    # fresh SileroVoiceActivityDetector (a new ONNX session) on every wake
    # event just to run the boundary check would add avoidable per-wake
    # inference-session overhead; `.reset()` between calls is cheap.
    boundary_probe_vad = SileroVoiceActivityDetector()
    boundary_probe_vad.process_array(np.zeros(capture.VAD_CHUNK_SAMPLES, dtype=np.float32))
    boundary_probe_vad.reset()

    if cfg.input_mode == "alsa":
        frames = capture.alsa_frames(cfg.capture_device, hardware_aec=cfg.hardware_aec)
    else:
        assert cfg.fixture_path is not None
        frames = capture.fixture_frames(cfg.fixture_path)

    capture_frames = max(
        1, (cfg.capture_ms * capture.SAMPLE_RATE) // (capture.FRAME_SAMPLES * 1000)
    )
    preroll = vad_capture.PrerollBuffer(cfg.preroll_ms)
    # Frame counter for the ~10 s AEC residual logging cadence (125 × 80 ms = 10 s).
    _aec_frame_counter = 0
    _AEC_LOG_INTERVAL = 125
    # detector-config-hardening: count of consecutive raw frames scoring at
    # or above cfg.confidence, tracked in-loop (see the predict() call below
    # for why this is NOT delegated to openwakeword's own patience kwarg).
    _wake_patience_streak = 0

    # Arm the liveness clock before the first frame. If the capture device is
    # absent at startup, alsa_frames blocks in its reopen loop and no frame
    # ever arrives — without this, `_audio_loop_started` would stay false and
    # /health would report a permanent false 200, so the watchdog could never
    # restart a stuck-from-boot container. Stamping here makes the age grow
    # from loop entry so a never-ticking loop trips 503 after the threshold.
    health.note_audio_loop_tick()

    while True:
        # No-wake follow-up window. A prior turn's `/listen` response asked us
        # to re-arm capture WITHOUT OpenWakeWord until a deadline (the BBC
        # "what would you like to play?" prompt, etc.). Driven on the loop
        # thread (it consumes `frames`); armed off-thread by the alsa dispatch,
        # synchronously by the fixture dispatch. One hop: the window itself
        # never arms another.
        arm = follow_up.take_pending_follow_up()
        superseded = False
        if arm is not None:
            # A superseding wake (a barge-in during the orchestrator's
            # response) advances the active epoch past the arm's originating
            # turn. Such an arm is stale: the newer turn now owns the listen
            # window + duck, so driving the window — and especially its
            # timeout `/listening/cancel` — would target the WRONG token.
            # Drop it (the orchestrator's epoch gate already supersedes the
            # stale turn). `epoch == 0` is unstamped/back-compat: not checkable.
            superseded = follow_up.follow_up_arm_superseded(arm)
            if superseded:
                LOG.info(
                    "follow_up.superseded epoch=%d active=%d — dropping stale arm",
                    arm.epoch,
                    audio_playback.get_active_epoch(),
                )
        if arm is not None and not superseded and time.monotonic_ns() < arm.deadline_ns:
            windows._run_follow_up_window(
                cfg,
                frames,
                vad,
                capture_frames=capture_frames,
                arm=arm,
                listen_token=follow_up.get_current_listen_token(),
            )
            # Per-turn cleanup, mirroring the wake-turn exit: reset the wake
            # model so the captured tail can't re-trigger, drop the in-capture
            # AEC residual, and flush any queued audio.
            if hasattr(model, "reset"):
                model.reset()
            _aec_frame_counter = 0
            capture._aec_residual.reset()
            _wake_patience_streak = 0
            capture.flush_capture_queue()
            continue

        try:
            frame = next(frames)
        except StopIteration:
            LOG.info("input stream ended")
            return
        # Audio-loop liveness heartbeat: stamp once per consumed frame on this
        # (frame-consuming) thread so /health can distinguish a live loop from
        # one that has wedged while the unit still reports active. Never stamped
        # in the PortAudio callback — that would keep ticking even if the
        # detect loop itself were starved.
        health.note_audio_loop_tick()
        # Stamp each frame as it arrives so slice_from(T - PREROLL_MS) is precise.
        preroll.append(frame.copy(), time.monotonic_ns())

        # Periodic AEC residual emission: every 125 frames (~10 s), call
        # residual_rms_dbfs() and log iff residual data is available (stereo path).
        _aec_frame_counter += 1
        if _aec_frame_counter >= _AEC_LOG_INTERVAL:
            _aec_frame_counter = 0
            rms_db = capture.residual_rms_dbfs()
            if rms_db is not None:
                LOG.info("aec.residual rms_db=%.1f", rms_db)

        # detector-config-hardening: patience is deliberately NOT implemented
        # via openwakeword's own `predict(patience=..., threshold=...)`
        # kwargs — in the installed 0.6.0, that mechanism reads
        # `self.prediction_buffer` (the PREVIOUS frames' post-patience,
        # already-zeroed scores) rather than raw scores, so the very first
        # high frame zeroes itself into history and every subsequent frame
        # sees only zeros in its lookback window: it can never fire again
        # (confirmed both by tracing model.py's predict() and empirically
        # against the installed Model — a sustained high score never returns
        # non-zero once patience is passed). We therefore track
        # N-consecutive-raw-scores-above-gate ourselves and call predict()
        # exactly as before.
        scores = model.predict(frame)
        best_score = max(scores.values()) if scores else 0.0
        if best_score < cfg.confidence:
            _wake_patience_streak = 0
            continue
        if cfg.wake_patience > 0:
            _wake_patience_streak += 1
            if _wake_patience_streak < cfg.wake_patience:
                continue
            _wake_patience_streak = 0

        wake_detect_ns = time.monotonic_ns()
        # Discard the partial pre-wake AEC residual window: it's <10 s and
        # the post-capture window will be contaminated by in-capture speech
        # unless we drop both the accumulator and the counter here, then
        # again at each exit path of the wake branch below.
        _aec_frame_counter = 0
        capture._aec_residual.reset()
        wake_turn.handle_wake_turn(
            cfg,
            frames,
            vad,
            boundary_probe_vad=boundary_probe_vad,
            preroll=preroll,
            capture_frames=capture_frames,
            best_score=best_score,
            wake_detect_ns=wake_detect_ns,
            clip_spool=clip_spool,
        )

        # Uniform per-turn cleanup (previously duplicated across ~5 exit
        # paths): reset the wake model so the captured tail doesn't immediately
        # re-trigger, and drop the in-capture R-channel residual so the next
        # idle 10 s window is clean.
        if hasattr(model, "reset"):
            model.reset()
        _aec_frame_counter = 0
        capture._aec_residual.reset()
        _wake_patience_streak = 0
        # Ghost-wake guard: flush any audio that buffered in the capture
        # queue DURING this turn (e.g. an impatient re-ask) so it cannot
        # drain into the detector as a spurious second wake. Complements the
        # model.reset() above (which suppresses the captured tail) by
        # clearing the queued backlog itself. A genuine new wake spoken after
        # this point fills the queue afresh and still triggers.
        capture.flush_capture_queue()


def idle_forever() -> None:
    LOG.info("RADIOBOX_WAKE_ENABLED=false; idling without opening capture or detector")
    while True:
        time.sleep(3600)


def main() -> int:
    logging.basicConfig(
        level=os.environ.get("RADIOBOX_WAKE_LOG_LEVEL", "INFO").upper(),
        format="%(asctime)s %(levelname)s %(name)s %(message)s",
    )
    try:
        cfg = config.load_config()
    except RuntimeError as err:
        LOG.error("config error: %s", err)
        return 2

    LOG.info(
        "radiobox-wakeword starting input=%s source=%s model=%s capture_ms=%d enabled=%s",
        cfg.input_mode,
        cfg.capture_device if cfg.input_mode == "alsa" else cfg.fixture_path,
        cfg.model_name,
        cfg.capture_ms,
        cfg.enabled,
    )

    # voice-timers §5.4 — runtime check that the configured default chime
    # file actually exists in the image. Image build also checks (in the
    # Containerfile) but operators can override RADIOBOX_CHIME_FILE to a
    # name that isn't shipped — this catches that misconfig at startup.
    default_chime = os.environ.get("RADIOBOX_CHIME_FILE", "timer-fire.wav")
    chime_path = chime.CHIME_DIR / default_chime
    if not chime_path.exists():
        LOG.warning(
            "voice-timers §5.4: configured chime %r not found at %s; "
            "/chime/start will return chime_wav_not_found until fixed",
            default_chime, chime.CHIME_DIR,
        )

    # Start the health server in ALL modes (including disabled) so the
    # container healthcheck always has an endpoint to probe. In disabled mode
    # audio_loop_liveness() reports alive (enabled=False), so /health returns
    # 200 and HealthOnFailure=kill does not thrash a deliberately-disabled
    # deployment. Must be started before the disabled idle path below.
    health_thread = threading.Thread(
        target=http_server.run_health_server,
        args=(cfg,),
        daemon=True,
        name="wakeword-health-server"
    )
    health_thread.start()

    if not cfg.enabled:
        idle_forever()
        return 0

    try:
        run_loop(cfg)
    except KeyboardInterrupt:
        LOG.info("interrupted, exiting")
        return 0
    except Exception:
        LOG.exception("fatal error in run loop")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
