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
        LOG.info(
            "wake detected model=%s confidence=%.3f capturing %d ms",
            cfg.model_name,
            best_score,
            cfg.capture_ms,
        )

        # wake-speaker-warmup: open the amplifier's input gate NOW, at the
        # earliest possible moment — before `/listening/start` and long before
        # the reply. Non-blocking; a no-op when disabled or already warm. If
        # `/listening/start` below reports audio was already playing, we stop
        # it again (redundant, harmless). See `start_warmup`.
        warmup.start_warmup(cfg)

        # Generate a fresh turn ID for this utterance.
        turn_id = new_turn_id()
        set_turn_id(turn_id)

        # Pause/duck active audio playback (alsa mode only) so capture isn't
        # contaminated by music/speech leaking through the same device. The
        # orchestrator decides between pause (resolver) and attenuate (chime).
        listen_token: object | None = None
        # Per-turn epoch echoed up on THIS turn's /listen. Kept as a local
        # (not read from the global) because the async dispatch thread may
        # run after the loop has moved on to a newer turn — the global would
        # then be the newer epoch. `0` = unstamped.
        epoch: int = 0
        if cfg.input_mode == "alsa":
            try:
                response = requests.post(
                    f"{cfg.orchestrator_url}/listening/start",
                    timeout=cfg.listening_start_timeout_s,
                )
                response.raise_for_status()
                try:
                    payload = response.json()
                    result = payload.get("result") or {}
                    # Capture the listen window's monotonic token so we
                    # can echo it back on `/listening/cancel`. Older
                    # orchestrator builds omit the field; absence falls
                    # back to "cancel whatever is current" on the
                    # orchestrator side (back-compat path).
                    listen_token = result.get("listen_token")
                    # Mirror the token so a follow-up window opened off this
                    # turn can cancel the listen window on a silent timeout.
                    follow_up.set_current_listen_token(listen_token)
                    # Mirror the per-turn epoch. Set the global (latest turn,
                    # read by the /play-canned gate) AND keep the per-turn
                    # local to stamp on this turn's /listen.
                    epoch_val = result.get("epoch")
                    if isinstance(epoch_val, int) and epoch_val > 0:
                        epoch = epoch_val
                        audio_playback.set_active_epoch(epoch)
                    # wake-speaker-warmup: audio was already playing (BBC/
                    # Spotify paused, or a chime ducked) — the gate is already
                    # open, so the warm-up is redundant. Stop it.
                    if result.get("paused") is True or result.get("chime_ducked") is True:
                        warmup.stop_warmup()
                except (ValueError, AttributeError):
                    pass
            except requests.RequestException as err:
                LOG.warning(
                    "listening/start failed; proceeding without pause: %s", err
                )

        # Open capture immediately — no synchronous pre-capture cue. The
        # preroll ring buffer carries the wake phrase plus any leading
        # command audio into the dispatched WAV (orchestrator strips the
        # wake phrase post-ASR).
        preroll_slice = preroll.slice_from(
            wake_detect_ns - cfg.preroll_ms * 1_000_000
        )
        capture_open_ns = time.monotonic_ns()
        LOG.info(
            "wake.capture_open t_since_detect_ms=%d preroll_bytes=%d",
            (capture_open_ns - wake_detect_ns) // 1_000_000,
            int(preroll_slice.nbytes),
        )

        # voice-reliability/02-vad-short-command-endpointing: if speech was
        # still ongoing right at the wake→capture handoff (the preroll's
        # tail), relax window 1's min-speech gate to "any chunk counts" —
        # the sustained-speech evidence min_speech_ms normally requires live
        # was already supplied by the preroll. See
        # DEFAULT_VAD_PREROLL_BOUNDARY_MS for the corpus evidence and the
        # false-wake-corpus safety argument.
        #
        # alsa-only, matching the no-preroll framing of window 2 and the
        # existing preroll/boop semantics: fixture mode has no real preroll
        # ring buffer (no continuous mic stream, no `/listening/start`, no
        # boop), so neither mechanism should apply there — it would make
        # the "late-boop suppressed in fixture mode" behaviour depend on
        # incidental fixture WAV content instead of being fixed by mode.
        preroll_boundary_speech = False
        if cfg.input_mode == "alsa":
            preroll_boundary_speech = vad_capture.preroll_tail_has_speech(
                preroll_slice,
                threshold=cfg.vad_threshold,
                boundary_ms=cfg.vad_preroll_boundary_ms,
                probe_vad=boundary_probe_vad,
            )
            if cfg.vad_prime_from_preroll:
                # Prime the SAME `vad` instance window 1 is about to use —
                # must happen after the (independent, throwaway-VAD)
                # boundary check above and before vad_endpointed_capture
                # below, with no `vad.reset()` in between, or the priming
                # is discarded.
                vad_capture.prime_vad_with_preroll(vad, preroll_slice)
        window1_min_speech_ms = 0 if preroll_boundary_speech else cfg.vad_min_speech_ms

        with trace_span(
            "wake.capture",
            {
                "wake_confidence": round(float(best_score), 4),
                "wake_model": cfg.model_name,
                "preroll_bytes": int(preroll_slice.nbytes),
                "preroll_boundary_speech": bool(preroll_boundary_speech),
            },
        ) as span_attrs:
            captured, speech_seen, speech_ms, no_speech_bailed, first_speech_ns = (
                vad_capture.vad_endpointed_capture(
                    frames,
                    vad,
                    max_frames=capture_frames,
                    tail_ms=cfg.vad_tail_ms,
                    no_speech_ms=cfg.vad_no_speech_ms,
                    threshold=cfg.vad_threshold,
                    min_speech_ms=window1_min_speech_ms,
                )
            )
            span_attrs["vad_endpointed"] = bool(speech_seen and not no_speech_bailed)
            span_attrs["vad_speech_ms"] = int(speech_ms)
            span_attrs["vad_no_speech_bailed"] = bool(no_speech_bailed)
            # Wake-to-command gap: ms from the wake-detect event to the first
            # VAD chunk that crossed threshold in this live capture. Omitted
            # (not 0/-1) when no chunk crossed, so "no command" stays
            # distinguishable from "command at t=0".
            if first_speech_ns is not None:
                span_attrs["wake_to_command_gap_ms"] = (
                    first_speech_ns - wake_detect_ns
                ) // 1_000_000

        # Reset VAD state so the next utterance starts fresh.
        vad.reset()

        # wake-clip-corpus: spool this wake's audio (wake phrase via preroll +
        # first window) on EVERY detection — the no-speech bails are exactly
        # the false-wake corpus. Best-effort and off-thread for the upload;
        # never blocks or breaks the turn.
        if clip_spool is not None:
            clip_spool.save_async(
                preroll=preroll_slice,
                captured=captured,
                turn_id=turn_id,
                confidence=best_score,
            )

        # Decide what to do with this wake turn. The no-speech-bail decision
        # tree (late-boop second window / give-up) and the tick/ack
        # suppression rules are pure functions in turn_policy; this loop is the
        # driver that gathers facts, asks the policy, and enacts the returned
        # TurnAction. See the `wake-word-loop` spec.
        #
        # Post-AEC the preroll-rescue path is gone. The rare "wake fired late
        # on a fast one-shot, so the command lived in the preroll" case now
        # falls to the boop-then-listen second window (the user re-states after
        # the "go ahead" cue) rather than being rescued from the preroll —
        # cleaner now that AEC keeps the preroll free of playback bleed, and
        # the snappy 500 ms first-window bail keeps the boop prompt quick. So a
        # genuine no-speech bail always opens the second window.
        on_no_speech_path = no_speech_bailed or not speech_seen
        if on_no_speech_path:
            LOG.info(
                "wake.no_speech model=%s confidence=%.3f no_speech_ms=%d",
                cfg.model_name,
                best_score,
                cfg.vad_no_speech_ms,
            )

        action = decide_after_first_window(
            FirstWindowFacts(
                input_mode=cfg.input_mode,
                speech_seen=speech_seen,
                no_speech_bailed=no_speech_bailed,
                captured=bool(captured),
                late_boop_available=canned.late_boop_available(),
            )
        )

        if action.kind == ActionKind.DISPATCH:
            dispatch._execute_dispatch(
                cfg,
                action,
                turn_id=turn_id,
                best_score=best_score,
                captured=captured,
                preroll_slice=preroll_slice,
                epoch=epoch,
            )
        elif action.kind == ActionKind.OPEN_SECOND_WINDOW:
            windows._run_second_window(
                cfg,
                frames,
                vad,
                capture_frames=capture_frames,
                turn_id=turn_id,
                best_score=best_score,
                wake_detect_ns=wake_detect_ns,
                listen_token=listen_token,
                epoch=epoch,
            )
        elif action.kind == ActionKind.GIVE_UP:
            # Late-boop suppressed (missing boop asset): terminal give-up,
            # release the orchestrator's listen window now.
            if action.cancel_listen:
                dispatch.post_listening_cancel(cfg, listen_token)
        # ActionKind.NOTHING: speech-seen but nothing captured, or fixture-mode
        # no-speech — return to listening with no dispatch and no cancel.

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
