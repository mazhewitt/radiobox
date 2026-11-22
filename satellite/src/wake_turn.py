"""The per-wake turn: cues, capture window 1, and the turn-policy action.

Everything the detect loop does once OpenWakeWord fires, up to (but not
including) the uniform per-turn cleanup the loop itself owns. Split out of
``wakeword.py``; behaviour is unchanged.
"""
from __future__ import annotations

import logging
from typing import Iterator

import numpy as np
import requests

import audio_playback
import canned
import config
import dispatch
import follow_up
import time
import vad_capture
import warmup
import windows

try:
    from span import new_turn_id, set_turn_id, span as trace_span
except ImportError:
    from src.span import new_turn_id, set_turn_id, span as trace_span

try:
    from turn_policy import (
        ActionKind,
        FirstWindowFacts,
        decide_after_first_window,
        preroll_boundary_applies,
        window1_min_speech_ms,
    )
except ImportError:
    from src.turn_policy import (
        ActionKind,
        FirstWindowFacts,
        decide_after_first_window,
        preroll_boundary_applies,
        window1_min_speech_ms,
    )

LOG = logging.getLogger("radiobox.wakeword")


def handle_wake_turn(
    cfg: config.Config,
    frames: Iterator[np.ndarray],
    vad,
    *,
    boundary_probe_vad,
    preroll: vad_capture.PrerollBuffer,
    capture_frames: int,
    best_score: float,
    wake_detect_ns: int,
    clip_spool,
    verifier_score: float | None = None,
) -> None:
    """Drive one wake-initiated turn: cues, window 1, and the policy action.

    `verifier_score` (None when the verifier is off or skipped) is recorded
    on the `wake.capture` span beside `wake_confidence` -- the accepted-fire
    record the verifier threshold is tuned from."""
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
    if preroll_boundary_applies(cfg.input_mode):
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
    window1_min_speech = window1_min_speech_ms(
        input_mode=cfg.input_mode,
        preroll_boundary_speech=preroll_boundary_speech,
        # Window 1's own onset bar (.scratch/family-voice-recognition-gap/01);
        # the after-boop and follow-up windows keep cfg.vad_min_speech_ms.
        vad_min_speech_ms=cfg.vad_onset_min_speech_ms,
    )
    # The lower onset probability bar rides with the onset min-speech gate.
    # When the preroll boundary has relaxed the gate to "any chunk counts",
    # keep the shared threshold so a wake word's trailing decay is judged
    # exactly as before.
    # (preroll_boundary_speech is only ever True in alsa mode.)
    window1_onset_threshold = (
        None if preroll_boundary_speech else cfg.vad_onset_threshold
    )

    with trace_span(
        "wake.capture",
        {
            "wake_confidence": round(float(best_score), 4),
            "wake_model": cfg.model_name,
            "preroll_bytes": int(preroll_slice.nbytes),
            "preroll_boundary_speech": bool(preroll_boundary_speech),
            **(
                {"verifier_score": round(float(verifier_score), 4)}
                if verifier_score is not None
                else {}
            ),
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
                min_speech_ms=window1_min_speech,
                onset_threshold=window1_onset_threshold,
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
    # first window + a 1500 ms tail past window 1) on EVERY detection — the
    # no-speech bails are exactly the false-wake corpus. The tail is filled
    # from frames read after this point (see ClipSpool.tee_frames) and the
    # clip is written when it completes: nothing in the turn waits on it.
    if clip_spool is not None:
        # NOT preroll_slice: the corpus needs more pre-detection audio than
        # the ASR does. The detector classifies a ~1.4 s window and fires
        # after the phrase ends, so a 600 ms slice saves a truncated phrase
        # that can no longer reproduce the detection offline (see
        # config.DEFAULT_CLIP_PREROLL_MS for the measured evidence).
        clip_spool.begin_tail_clip(
            preroll=preroll.slice_from(
                wake_detect_ns - cfg.wake_clip_preroll_ms * 1_000_000
            ),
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
    # the short (800 ms) first-window bail keeps the boop prompt quick. So a
    # genuine no-speech bail always opens the second window.
    facts = FirstWindowFacts(
        input_mode=cfg.input_mode,
        speech_seen=speech_seen,
        no_speech_bailed=no_speech_bailed,
        captured=bool(captured),
        late_boop_available=canned.late_boop_available(),
        speech_ms=speech_ms,
        vad_min_speech_ms=cfg.vad_onset_min_speech_ms,
        preroll_boundary_speech=preroll_boundary_speech,
    )
    if facts.on_no_speech_path:
        LOG.info(
            "wake.no_speech model=%s confidence=%.3f no_speech_ms=%d",
            cfg.model_name,
            best_score,
            cfg.vad_no_speech_ms,
        )

    # Did the live window clear the normal speech bar on its own, or only
    # because the preroll boundary vouched for it? The latter is the shape a
    # bare wake word makes when its trailing decay crosses the capture
    # boundary — and also the shape a short command makes. The policy uses it
    # for the tick only, where guessing wrong is cheap.
    if facts.relaxed_gate_only:
        LOG.info(
            "wake.tick_held speech_ms=%d min_speech_ms=%d — capture may be "
            "wake-phrase-only, letting the outcome speak instead",
            speech_ms,
            cfg.vad_onset_min_speech_ms,
        )
    action = decide_after_first_window(facts)

    if action.kind == ActionKind.DISPATCH:
        dispatch._execute_dispatch(
            cfg,
            action,
            turn_id=turn_id,
            best_score=best_score,
            captured=captured,
            preroll_slice=preroll_slice,
            epoch=epoch,
            # Fixture mode dispatches the fixture file synchronously; live
            # capture dispatches preroll + capture on a daemon thread.
            wake_wav_source=(
                dispatch.fixture_file_wav(cfg)
                if cfg.input_mode == "fixture"
                else dispatch.preroll_plus_capture_wav
            ),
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
        canned.warn_cue_missing_once("boop")
        if action.cancel_listen:
            dispatch.post_listening_cancel(cfg, listen_token)
    # ActionKind.NOTHING: speech-seen but nothing captured, or fixture-mode
    # no-speech — return to listening with no dispatch and no cancel.
