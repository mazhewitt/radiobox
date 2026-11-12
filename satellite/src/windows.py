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
        FollowUpActionKind,
        FollowUpEvent,
        FollowUpEventKind,
        FollowUpPhase,
        LATE_BOOP_CUE,
        SecondWindowFacts,
        SecondWindowPlanFacts,
        decide_after_second_window,
        follow_up_start,
        follow_up_step,
        plan_follow_up_cue,
        plan_second_window,
    )
except ImportError:
    from src.turn_policy import (
        ActionKind,
        FollowUpActionKind,
        FollowUpEvent,
        FollowUpEventKind,
        FollowUpPhase,
        LATE_BOOP_CUE,
        SecondWindowFacts,
        SecondWindowPlanFacts,
        decide_after_second_window,
        follow_up_start,
        follow_up_step,
        plan_follow_up_cue,
        plan_second_window,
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
    plan = plan_second_window(
        SecondWindowPlanFacts(
            reprompt=reprompt,
            vad_no_speech_ms=cfg.vad_no_speech_ms,
            second_window_no_speech_ms=cfg.second_window_no_speech_ms,
            capture_frames=capture_frames,
            sample_rate=capture.SAMPLE_RATE,
            frame_samples=capture.FRAME_SAMPLES,
        )
    )
    if plan.wait_for_warmup_gate:
        gate_wait_ns = warmup.warmup_gate_wait_ns()
        if gate_wait_ns > 0:
            LOG.info("wake.late_boop_gated wait_ms=%d", gate_wait_ns // 1_000_000)
            time.sleep(gate_wait_ns / 1_000_000_000)
    if plan.cue == LATE_BOOP_CUE:
        canned.play_late_boop()
    # Drain grace (see SECOND_WINDOW_DRAIN_MS in turn_policy).
    time.sleep(plan.drain_ms / 1000)
    # Drain any audio captured during the boop so VAD starts fresh.
    vad.reset()
    second_no_speech_ms = plan.no_speech_ms
    second_max_frames = plan.max_frames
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
            allow_reprompt=plan.allow_reprompt,  # one hop; see plan_second_window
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
    # A window armed with no spoken prompt (the continuation window,
    # `.scratch/satellite-post-wake-endpointing/02`) is cued by the boop, then
    # drained — see `turn_policy.plan_follow_up_cue`.
    cue_plan = plan_follow_up_cue(prompt_spoken=arm.prompt_spoken)
    if cue_plan.wait_for_warmup_gate:
        gate_wait_ns = warmup.warmup_gate_wait_ns()
        if gate_wait_ns > 0:
            LOG.info("follow_up.boop_gated wait_ms=%d", gate_wait_ns // 1_000_000)
            time.sleep(gate_wait_ns / 1_000_000_000)
    if cue_plan.cue == LATE_BOOP_CUE:
        canned.play_late_boop()
    if cue_plan.drain_ms:
        time.sleep(cue_plan.drain_ms / 1000)
    # The decisions live in `turn_policy.follow_up_step`; this loop feeds it
    # clock/capture/dispatch events and enacts its actions in order.
    state = follow_up_start(
        vad_no_speech_ms=cfg.vad_no_speech_ms,
        second_window_no_speech_ms=cfg.second_window_no_speech_ms,
        # Fixture mode never opened a listen window, so there is nothing to
        # cancel on timeout.
        listen_window_open=cfg.input_mode == "alsa",
    )
    event = FollowUpEvent(
        FollowUpEventKind.DEADLINE_CHECK,
        deadline_passed=not time.monotonic_ns() < arm.deadline_ns,
    )
    while True:
        state, actions = follow_up_step(state, event)
        if state.phase is FollowUpPhase.RESOLVED:
            LOG.info("follow_up.resolved epoch=%d — window closed", arm.epoch)
            return
        if state.phase is FollowUpPhase.TIMED_OUT:
            LOG.info(
                "follow_up.timeout epoch=%d — returning to wake-listening", arm.epoch
            )
            # Signal deadline-expiry so the orchestrator restores the duck now
            # rather than waiting for its listen-watchdog.
            for action in actions:
                if action.kind is FollowUpActionKind.CANCEL_LISTEN:
                    dispatch.post_listening_cancel(cfg, listen_token)
            return
        if state.phase is FollowUpPhase.AT_LOOP_HEAD:
            if event.kind is FollowUpEventKind.DISPATCHED:
                # Class-4 discard: window stays open, re-arm within the SAME
                # deadline (cross-talk must not extend the window).
                LOG.info("follow_up.discard epoch=%d — re-arming", arm.epoch)
            event = FollowUpEvent(
                FollowUpEventKind.DEADLINE_CHECK,
                deadline_passed=not time.monotonic_ns() < arm.deadline_ns,
            )
            continue
        (action,) = actions
        if action.kind is FollowUpActionKind.RESET_VAD:
            vad.reset()
            event = FollowUpEvent(
                FollowUpEventKind.REMAINING,
                remaining_ms=(arm.deadline_ns - time.monotonic_ns()) // 1_000_000,
            )
        elif action.kind is FollowUpActionKind.CAPTURE:
            with trace_span(
                "follow_up.capture",
                {"no_speech_ms": action.no_speech_ms, "epoch": arm.epoch},
            ) as span_attrs:
                captured, speech_seen, speech_ms, no_speech_bailed, _ = (
                    vad_capture.vad_endpointed_capture(
                        frames,
                        vad,
                        max_frames=capture_frames,
                        tail_ms=cfg.vad_tail_ms,
                        no_speech_ms=action.no_speech_ms,
                        threshold=cfg.vad_threshold,
                        min_speech_ms=cfg.vad_min_speech_ms,
                    )
                )
                span_attrs["vad_endpointed"] = bool(
                    speech_seen and not no_speech_bailed
                )
                span_attrs["vad_speech_ms"] = int(speech_ms)
            # Liveness heartbeat: the window can span many seconds across
            # discards (each capture waits up to the second-window patience),
            # so stamp here — the main detect loop's per-frame tick doesn't run
            # while we're in the window, and a stale clock would false-trip
            # /health into a restart.
            health.note_audio_loop_tick()
            event = FollowUpEvent(
                FollowUpEventKind.CAPTURED,
                captured=bool(captured),
                speech_seen=bool(speech_seen),
                no_speech_bailed=bool(no_speech_bailed),
            )
        elif action.kind is FollowUpActionKind.DISPATCH:
            # Dispatch the reply SYNCHRONOUSLY: its response decides whether
            # the window stays open (discard) or closes (resolved). No
            # satellite-local cue — the orchestrator's prompt/confirmation is
            # the feedback, exactly like the after-boop second window. The
            # ORIGINATING epoch rides the request so the orchestrator matches
            # it to this open window.
            fu_turn_id = new_turn_id()
            set_turn_id(fu_turn_id)
            # wake-speaker-warmup: a follow-up answer is a fresh spoken turn
            # with no preceding wake in THIS loop iteration — the gate may have
            # re-armed while the user heard the clarifying prompt and formed
            # their reply. Warm it now, before the (synchronous) dispatch, so
            # it is open by the time the reply plays. The same result-dispatch
            # teardown applies.
            warmup.start_warmup(cfg)
            wav_bytes = dispatch.encode_wav(np.concatenate(captured))
            LOG.info(
                "follow_up.dispatch epoch=%d speech_ms=%d", arm.epoch, speech_ms
            )
            signal = dispatch.dispatch(
                cfg,
                wav_bytes,
                confidence=0.0,
                turn_id=fu_turn_id,
                epoch=arm.epoch,
                source="follow_up",
            )
            event = FollowUpEvent(
                FollowUpEventKind.DISPATCHED,
                expecting_followup=bool(
                    signal is not None and signal.expecting_followup
                ),
            )
