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

LOG = logging.getLogger("radiobox.wakeword")


@dataclass(frozen=True)
class FollowUpSignal:
    """The no-wake follow-up signal mirrored from a `/listen` response.

    The orchestrator carries a *duration* (`followup_window_ms`), not an
    absolute deadline: the two boxes keep independent monotonic clocks, so
    the satellite localizes its own deadline as
    ``time.monotonic_ns() + window_ms * 1_000_000`` on receipt (see
    `attach_follow_up_signal` in the orchestrator). ``window_ms`` is only
    meaningful when ``expecting_followup`` is True.
    """

    expecting_followup: bool
    window_ms: int = 0


def parse_follow_up_signal(payload: object) -> FollowUpSignal | None:
    """Pull the follow-up signal out of a `/listen` response body.

    The signal is flattened into the envelope's ``result`` object
    (`attach_follow_up_signal`): ``result.expecting_followup`` /
    ``result.followup_window_ms``. Returns None when the response is not a
    JSON object, carries no result, or omits the signal (an ordinary turn —
    every existing orchestrator build, byte-compatible).
    """
    if not isinstance(payload, dict):
        return None
    result = payload.get("result")
    if not isinstance(result, dict):
        return None
    if not result.get("expecting_followup"):
        return None
    window_ms = result.get("followup_window_ms")
    if not isinstance(window_ms, int) or window_ms <= 0:
        return None
    return FollowUpSignal(expecting_followup=True, window_ms=window_ms)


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
    """A pending no-wake follow-up window the loop must drive next iteration."""

    deadline_ns: int
    epoch: int


def arm_follow_up(signal: "FollowUpSignal | None", *, epoch: int) -> None:
    """Arm a follow-up window from a dispatch's response signal.

    No-op when ``signal`` is None / not expecting a follow-up. Called by the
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
        _pending_follow_up = FollowUpArm(deadline_ns=deadline_ns, epoch=epoch)
    LOG.info(
        "follow_up.armed window_ms=%d epoch=%d", signal.window_ms, epoch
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
