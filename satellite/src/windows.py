"""The two secondary capture windows driven off a wake turn.

The after-boop second window ("go ahead, I'm still listening") and the no-wake
follow-up window opened by an orchestrator clarifying prompt. Split out of
``wakeword.py``; behaviour is unchanged.
"""
from __future__ import annotations

import logging
import time
from typing import Iterator

import numpy as np

import canned
import capture
import config
import dispatch
import follow_up
import health
import vad_capture
import warmup

try:
    from span import new_turn_id, set_turn_id, span as trace_span
except ImportError:
    from src.span import new_turn_id, set_turn_id, span as trace_span

try:
    from turn_policy import (
        ActionKind,
        SecondWindowFacts,
        decide_after_second_window,
    )
except ImportError:
    from src.turn_policy import (
        ActionKind,
        SecondWindowFacts,
        decide_after_second_window,
    )

LOG = logging.getLogger("radiobox.wakeword")


def _run_reprompt_window(
    cfg: config.Config,
    frames: Iterator[np.ndarray],
    vad,
    *,
    capture_frames: int,
    arm: "follow_up.FollowUpArm",
    listen_token: object | None,
) -> None:
    """Drive the after-boop window for a turn the ORCHESTRATOR short-circuited.

    `.scratch/archive/boop-then-nothing-listens/01`: window 1 latched on the wake
    word's own trailing decay and dispatched the bare wake phrase, so the
    transcript stripped to empty and the orchestrator played the late-boop.
    That boop means "go ahead, I'm listening" — the same thing it means when
    the satellite plays it after a no-speech window 1 — so it gets the same
    window behind it. The only difference is WHO played the cue, which is why
    this is `_run_second_window` with the boop suppressed.

    What the window captures is an ordinary command on the SAME turn: it
    dispatches `source=wakeword` under the originating turn_id / epoch / wake
    confidence, so it routes exactly as it would have in one breath. One hop
    — its own response can never arm a further window — so a user who says
    nothing but "hey jarvis" again gets one boop, not a ping-pong.
    """
    LOG.info("wake.reprompt_window_open epoch=%d", arm.epoch)
    _run_second_window(
        cfg,
        frames,
        vad,
        capture_frames=capture_frames,
        turn_id=arm.turn_id,
        best_score=arm.confidence,
        wake_detect_ns=None,
        listen_token=listen_token,
        epoch=arm.epoch,
        reprompt=True,
    )


def _run_second_window(
    cfg: config.Config,
    frames: Iterator[np.ndarray],
    vad,
    *,
    capture_frames: int,
    turn_id: str,
    best_score: float,
    wake_detect_ns: int | None,
    listen_token: object | None,
    epoch: int = 0,
    reprompt: bool = False,
) -> None:
    """Play the late-boop, open a second VAD window, and act on its outcome.

    Option 2 (unified-barge-in follow-up): the late-boop is a "go ahead, I'm
    still listening" prompt, not a "gave up" cue. After firing the boop we
    re-open capture so the user can speak their command. If the second window
    also no-speeches, we truly give up and release the orchestrator's listen
    window.

    wake-warmup-boop-race: on a COLD turn (the amp gate was closed at wake
    detection, so `start_warmup` is still in flight) the boop would otherwise
    fire while the gate is still opening and be swallowed — the user hears
    nothing and the turn silently abandons. Defer the boop until the warm-up's
    gate-open lead-in has elapsed (`warmup_gate_wait_ns`); on a WARM turn
    (warm-up already finished/stopped/disabled) this is a zero-wait no-op, so
    warm-turn boop timing — and the after-boop no-speech clock, which starts
    right after this call — is unchanged.

    ``reprompt=True`` ⇒ the ORCHESTRATOR already played the boop (see
    `_run_reprompt_window`): skip the cue and the warm-up gate wait — the amp
    is demonstrably open, a boop just came out of it — and keep only the drain
    delay, since that boop is still in the mic's queue. Everything downstream
    is identical, which is the point: one cue, one meaning, one window behind
    it. A `reprompt` dispatch does NOT arm a further window (one hop).
    """
    if not reprompt:
        gate_wait_ns = warmup.warmup_gate_wait_ns()
        if gate_wait_ns > 0:
            LOG.info("wake.late_boop_gated wait_ms=%d", gate_wait_ns // 1_000_000)
            time.sleep(gate_wait_ns / 1_000_000_000)
        canned.play_late_boop()
    # Small grace for the boop to drain — on hardware with a separate
    # canned-ack sink this is just a courtesy delay; on UTM where mic+speaker
    # share the device, it stops the boop tone polluting the capture's
    # leading edge.
    time.sleep(0.25)
    # Drain any audio captured during the boop so VAD starts fresh.
    vad.reset()
    # Second window is more patient than the first: the user heard a "go
    # ahead" prompt and now needs time to start speaking.
    second_no_speech_ms = max(
        cfg.vad_no_speech_ms, cfg.second_window_no_speech_ms
    )
    # `capture_frames` is sized for a command alone (RADIOBOX_WAKE_CAPTURE_MS),
    # which is the right budget for window 1 — it opens while the user is
    # already speaking. This window opens while they are still deciding to,
    # so the same cap would silently make CAPTURE_MS the real patience:
    # at 4000 ms frames with 6000 ms of patience the window died at ~3.75 s
    # having never listened as long as it was told to, and a command begun at
    # 3.5 s would have been recorded for 0.5 s (dev VM, 2026-07-30). Give it
    # the wait AND the command.
    second_max_frames = capture_frames + (
        second_no_speech_ms * capture.SAMPLE_RATE
    ) // (capture.FRAME_SAMPLES * 1000)
    with trace_span(
        "wake.capture_after_boop",
        {
            "wake_confidence": round(float(best_score), 4),
            "wake_model": cfg.model_name,
            "no_speech_ms": second_no_speech_ms,
            # Same span for both entries into this window so the population
            # query stays one query; the flag separates who played the boop.
            "reprompt": bool(reprompt),
        },
    ) as span_attrs:
        (
            captured2,
            speech_seen2,
            speech_ms2,
            no_speech_bailed2,
            first_speech_ns2,
        ) = vad_capture.vad_endpointed_capture(
            frames,
            vad,
            max_frames=second_max_frames,
            tail_ms=cfg.vad_tail_ms,
            no_speech_ms=second_no_speech_ms,
            threshold=cfg.vad_threshold,
            min_speech_ms=cfg.vad_min_speech_ms,
        )
        span_attrs["vad_endpointed"] = bool(speech_seen2 and not no_speech_bailed2)
        span_attrs["vad_speech_ms"] = int(speech_ms2)
        span_attrs["vad_no_speech_bailed"] = bool(no_speech_bailed2)
        # Gap measured from the original wake-detect event (the boop + drain
        # delay is legitimately part of the gap here). A re-prompt window is
        # driven off an arm that does not carry the wake-detect stamp, so the
        # gap is simply not recorded there rather than measured from a
        # different origin and read as if it were the same number.
        if first_speech_ns2 is not None and wake_detect_ns is not None:
            span_attrs["wake_to_command_gap_ms"] = (
                first_speech_ns2 - wake_detect_ns
            ) // 1_000_000
    vad.reset()

    action2 = decide_after_second_window(
        SecondWindowFacts(
            speech_seen=speech_seen2,
            no_speech_bailed=no_speech_bailed2,
            captured=bool(captured2),
        )
    )
    if action2.kind == ActionKind.DISPATCH:
        LOG.info("wake.boop_then_listen_dispatch speech_ms=%d", speech_ms2)
        # No preroll for the second window — the wake phrase is far in the
        # past and the boop is just-played. No satellite-local cue here: the
        # boop already gave the user the "I'm listening" feedback.
        dispatch._execute_dispatch(
            cfg,
            action2,
            turn_id=turn_id,
            best_score=best_score,
            captured=captured2,
            epoch=epoch,
            # One hop: a re-prompted command that ITSELF strips to nothing
            # ("hey jarvis" again) must not earn another re-prompt. A skill's
            # own clarification window is still allowed — that's a question,
            # not a repeat of the same cue.
            allow_reprompt=not reprompt,
        )
    else:
        # Terminal "we gave up" branch — release the orchestrator's listen
        # window so audio resumes immediately rather than waiting for the
        # watchdog.
        LOG.info(
            "wake.no_speech_after_boop model=%s — returning to listening",
            cfg.model_name,
        )
        # voice-reliability/02-vad-short-command-endpointing: a double bail
        # (no speech in either window) ends with a spoken "I didn't catch
        # that" rather than silence — the user heard a boop promising
        # "I'm listening" and deserves to know the box gave up, not just
        # silent abandonment. Fire-and-forget on the canned-ack sink, same
        # failure tolerance as the boop (missing WAV → WARN, never crash).
        canned.play_didnt_catch_that()
        if action2.cancel_listen:
            dispatch.post_listening_cancel(cfg, listen_token)


def _run_follow_up_window(
    cfg: config.Config,
    frames: Iterator[np.ndarray],
    vad,
    *,
    capture_frames: int,
    arm: "follow_up.FollowUpArm",
    listen_token: object | None,
) -> None:
    """Drive a no-wake follow-up capture window until the deadline or a
    resolving reply.

    OpenWakeWord is NOT run: the orchestrator already holds the listen window
    and the duck open across the clarifying prompt, so we re-arm a
    VAD-endpointed capture directly. The window spans MULTIPLE captures — a
    class-4 discard (cross-talk / unparseable) keeps it open (the response
    carries `expecting_followup` again) and we re-arm within the SAME deadline,
    so a real answer spoken after some kitchen noise still lands. A resolving
    reply (dismissal / command / in-context answer) comes back with
    `expecting_followup` cleared and closes the window. On the deadline with no
    resolving reply, the satellite signals expiry via `/listening/cancel` so the
    orchestrator restores the duck promptly (its watchdog is the backstop).

    A re-wake ("hey jarvis …") spoken into the window is captured as ordinary
    audio and dispatched `source=follow_up`; the orchestrator strips the wake
    phrase and routes the remainder (OWW is deliberately not run concurrently in
    the first cut). One hop: a `source=follow_up` dispatch never itself arms a
    further window — enforced here (we never call `arm_follow_up`) and
    orchestrator-side (the `rounds_used` cap).
    """
    LOG.info("follow_up.window_open epoch=%d", arm.epoch)
    resolved = False
    while time.monotonic_ns() < arm.deadline_ns:
        vad.reset()
        remaining_ms = (arm.deadline_ns - time.monotonic_ns()) // 1_000_000
        if remaining_ms <= 0:
            break
        # Patient like the after-boop second window (the user is mid-reply),
        # but never wait past the window deadline.
        no_speech_ms = min(
            remaining_ms,
            max(cfg.vad_no_speech_ms, cfg.second_window_no_speech_ms),
        )
        with trace_span(
            "follow_up.capture",
            {"no_speech_ms": no_speech_ms, "epoch": arm.epoch},
        ) as span_attrs:
            captured, speech_seen, speech_ms, no_speech_bailed, _ = (
                vad_capture.vad_endpointed_capture(
                    frames,
                    vad,
                    max_frames=capture_frames,
                    tail_ms=cfg.vad_tail_ms,
                    no_speech_ms=no_speech_ms,
                    threshold=cfg.vad_threshold,
                    min_speech_ms=cfg.vad_min_speech_ms,
                )
            )
            span_attrs["vad_endpointed"] = bool(speech_seen and not no_speech_bailed)
            span_attrs["vad_speech_ms"] = int(speech_ms)
        # Liveness heartbeat: the window can span many seconds across discards
        # (each capture waits up to the second-window patience), so stamp here —
        # the main detect loop's per-frame tick doesn't run while we're in the
        # window, and a stale clock would false-trip /health into a restart.
        health.note_audio_loop_tick()
        if not captured:
            # The input stream is exhausted (fixture EOF) — no more audio will
            # arrive, so stop spinning the loop and fall to the timeout path
            # rather than busy-waiting until the deadline.
            break
        if not (speech_seen and not no_speech_bailed):
            # No speech this sub-capture — keep listening until the deadline.
            continue
        # Dispatch the reply SYNCHRONOUSLY: its response decides whether the
        # window stays open (discard) or closes (resolved). No satellite-local
        # cue — the orchestrator's prompt/confirmation is the feedback, exactly
        # like the after-boop second window. The ORIGINATING epoch rides the
        # request so the orchestrator matches it to this open window.
        fu_turn_id = new_turn_id()
        set_turn_id(fu_turn_id)
        # wake-speaker-warmup: a follow-up answer is a fresh spoken turn with
        # no preceding wake in THIS loop iteration — the gate may have re-armed
        # while the user heard the clarifying prompt and formed their reply.
        # Warm it now, before the (synchronous) dispatch, so it is open by the
        # time the reply plays. The same result-dispatch teardown applies.
        warmup.start_warmup(cfg)
        wav_bytes = dispatch.encode_wav(np.concatenate(captured))
        LOG.info("follow_up.dispatch epoch=%d speech_ms=%d", arm.epoch, speech_ms)
        signal = dispatch.dispatch(
            cfg,
            wav_bytes,
            confidence=0.0,
            turn_id=fu_turn_id,
            epoch=arm.epoch,
            source="follow_up",
        )
        if signal is None or not signal.expecting_followup:
            LOG.info("follow_up.resolved epoch=%d — window closed", arm.epoch)
            resolved = True
            break
        # Class-4 discard: window stays open, re-arm within the SAME deadline
        # (cross-talk must not extend the window).
        LOG.info("follow_up.discard epoch=%d — re-arming", arm.epoch)
    if not resolved:
        LOG.info(
            "follow_up.timeout epoch=%d — returning to wake-listening", arm.epoch
        )
        # Signal deadline-expiry so the orchestrator restores the duck now
        # rather than waiting for its listen-watchdog. Fixture mode never
        # opened a listen window, so there is nothing to cancel.
        if cfg.input_mode == "alsa":
            dispatch.post_listening_cancel(cfg, listen_token)
