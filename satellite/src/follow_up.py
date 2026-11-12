"""No-wake follow-up window signalling for the satellite.

Parses the ``/listen`` response's follow-up signal, holds the one-shot arm the
detect loop drives next iteration, and mirrors the current listen token. Split
out of ``wakeword.py``; behaviour is unchanged.
"""
from __future__ import annotations

import logging
import threading
import time
from dataclasses import dataclass

import audio_playback
import config
import turn_policy

LOG = logging.getLogger("radiobox.wakeword")

# The two kinds of no-wake window a `/listen` response can ask for.
#
# CLARIFICATION — a skill left a question outstanding ("which station?"); the
# window answers THAT question and its reply dispatches `source=follow_up`.
#
# REPROMPT — the turn produced nothing to act on and the orchestrator played
# the late-boop, which means "go ahead, I'm listening". The window is the
# same after-boop capture a no-speech window 1 would have opened, and what it
# hears is an ordinary command (`source=wakeword`). See
# `.scratch/archive/boop-then-nothing-listens/01`.
KIND_CLARIFICATION = "clarification"
KIND_REPROMPT = "reprompt"


@dataclass(frozen=True)
class FollowUpSignal:
    """The no-wake window signal mirrored from a `/listen` response.

    The orchestrator carries a *duration* (`followup_window_ms`), not an
    absolute deadline: the two boxes keep independent monotonic clocks, so
    the satellite localizes its own deadline as
    ``time.monotonic_ns() + window_ms * 1_000_000`` on receipt (see
    `attach_follow_up_signal` in the orchestrator). ``window_ms`` is only
    meaningful when ``expecting_followup`` is True.

    For ``kind == KIND_REPROMPT`` the orchestrator sends no duration — the
    satellite already owns the after-boop window's patience, so tuning it
    tunes both paths — and ``window_ms`` is instead how long the ARM stays
    fresh (the loop picks it up on its next iteration, in milliseconds).
    """

    expecting_followup: bool
    window_ms: int = 0
    kind: str = KIND_CLARIFICATION
    # False ⇒ the response armed the window WITHOUT speaking a prompt (no
    # `tts`): the window is cued by the boop (`turn_policy.plan_follow_up_cue`).
    prompt_spoken: bool = True


def parse_follow_up_signal(payload: object) -> FollowUpSignal | None:
    """Pull the no-wake window signal out of a `/listen` response body.

    The signal is flattened into the envelope's ``result`` object
    (`attach_follow_up_signal` / `attach_reprompt_signal`):
    ``result.expecting_followup`` + ``result.followup_window_ms`` for a
    clarification window, ``result.expecting_reprompt`` (no duration) for a
    re-prompt. Returns None when the response is not a JSON object, carries
    no result, or omits both signals (an ordinary turn — every existing
    orchestrator build, byte-compatible).
    """
    if not isinstance(payload, dict):
        return None
    result = payload.get("result")
    if not isinstance(result, dict):
        return None
    window_ms = result.get("followup_window_ms")
    choice = turn_policy.choose_follow_up_signal(
        result.get("expecting_reprompt"),
        result.get("expecting_followup"),
        window_ms,
    )
    if choice == turn_policy.SIGNAL_REPROMPT:
        return FollowUpSignal(
            expecting_followup=True,
            window_ms=config.DEFAULT_REPROMPT_ARM_MS,
            kind=KIND_REPROMPT,
        )
    if choice is None:
        return None
    return FollowUpSignal(
        expecting_followup=True,
        window_ms=window_ms,
        prompt_spoken=bool(result.get("tts")),
    )


# No-wake follow-up arm. A wake-initiated dispatch whose `/listen` response
# carries `expecting_followup` arms a one-shot follow-up window: the next
# `run_loop` iteration drives a no-wake VAD capture (no OpenWakeWord) bounded
# by the localized deadline. The arm is written off-thread (the alsa wake
# dispatch runs on a daemon thread so the loop stays responsive for barge-in)
# and read by the loop, so it lives under a lock. `listen_token` is mirrored
# separately (the dispatch thread does not have it) so the follow-up window
# can POST `/listening/cancel` on a silent timeout.
_follow_up_lock = threading.Lock()
_pending_follow_up: "FollowUpArm | None" = None
_current_listen_token: object | None = None


@dataclass(frozen=True)
class FollowUpArm:
    """A pending no-wake window the loop must drive next iteration.

    ``turn_id`` and ``confidence`` are carried for a ``KIND_REPROMPT`` arm
    only: that window is a CONTINUATION of the wake turn that armed it, so
    its dispatch reuses the originating turn's id (one trace end to end) and
    its wake confidence (which gates the orchestrator's no-route apology).
    A clarification window mints its own turn id per reply and dispatches at
    confidence 0.0, so both stay at their defaults there.
    """

    deadline_ns: int
    epoch: int
    kind: str = KIND_CLARIFICATION
    turn_id: str = ""
    confidence: float = 0.0
    prompt_spoken: bool = True


def arm_follow_up(
    signal: "FollowUpSignal | None",
    *,
    epoch: int,
    turn_id: str = "",
    confidence: float = 0.0,
) -> None:
    """Arm a no-wake window from a dispatch's response signal.

    No-op when ``signal`` is None / not expecting a window. Called by the
    wake dispatch (sync in fixture mode, on the daemon thread in alsa mode);
    NOT by the follow-up window itself — a `source=follow_up` reply is one
    hop and must never arm a further window even if a response were to leak
    the flag.
    """
    if signal is None or not signal.expecting_followup:
        return
    deadline_ns = time.monotonic_ns() + signal.window_ms * 1_000_000
    global _pending_follow_up
    with _follow_up_lock:
        _pending_follow_up = FollowUpArm(
            deadline_ns=deadline_ns,
            epoch=epoch,
            kind=signal.kind,
            turn_id=turn_id,
            confidence=confidence,
            prompt_spoken=signal.prompt_spoken,
        )
    LOG.info(
        "follow_up.armed kind=%s window_ms=%d epoch=%d prompt_spoken=%s",
        signal.kind,
        signal.window_ms,
        epoch,
        signal.prompt_spoken,
    )


def take_pending_follow_up() -> "FollowUpArm | None":
    """Atomically pop the pending follow-up arm (one-shot)."""
    global _pending_follow_up
    with _follow_up_lock:
        arm = _pending_follow_up
        _pending_follow_up = None
    return arm


def follow_up_arm_superseded(arm: "FollowUpArm") -> bool:
    """True when a superseding wake advanced the active epoch past the arm's
    originating turn — the arm is stale and must be dropped (the newer turn now
    owns the listen window + duck, so driving the window or firing its timeout
    cancel would target the wrong turn). `epoch == 0` is unstamped/back-compat
    and not checkable, so it is never treated as superseded."""
    return arm.epoch > 0 and audio_playback.get_active_epoch() > arm.epoch


def set_current_listen_token(token: object | None) -> None:
    """Mirror the latest listen window's token (from `/listening/start`) so a
    follow-up window opened off the back of this turn can cancel it on a
    silent timeout. One conversation at a time, so a single slot suffices."""
    global _current_listen_token
    with _follow_up_lock:
        _current_listen_token = token


def get_current_listen_token() -> object | None:
    with _follow_up_lock:
        return _current_listen_token
