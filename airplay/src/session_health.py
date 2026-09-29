"""Pure stale-session core for the AirPlay sidecar.

State = (session-start stamp, last-audio stamp, stale latch); `now` is always
passed in so the predicate is table-testable. `AirplaySession` holds one
`SessionHealth` value and asks `is_stale`.
"""
from __future__ import annotations

import dataclasses
from dataclasses import dataclass
from typing import Optional


@dataclass(frozen=True)
class SessionHealth:
    started: Optional[float] = None
    last_audio: Optional[float] = None
    latched: bool = False


def reset(now: float) -> SessionHealth:
    """A (re)attach: fresh start stamp, no audio seen yet, latch cleared."""
    return SessionHealth(started=now, last_audio=None, latched=False)


def note_audio(state: SessionHealth, now: float) -> SessionHealth:
    """Real audio flowed. Does NOT clear the latch — once the reader has seen the
    session go idle, only a re-attach is trusted."""
    return dataclasses.replace(state, last_audio=now)


def mark_stale(state: SessionHealth) -> SessionHealth:
    """The FIFO has been idle past the window — latch stale."""
    return dataclasses.replace(state, latched=True)


def is_stale(state: SessionHealth, now: float, window: float) -> bool:
    """Latched, OR no real audio (since last audio / session start) past the window."""
    if state.latched:
        return True
    reference = state.last_audio or state.started
    if reference is None:
        return False
    return (now - reference) > window
