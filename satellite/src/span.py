"""Lightweight span helper for the satellite component.

Emits one `radiobox.span/v1` JSON line to stderr per measured stage.
Turn ID is stored in a contextvars.ContextVar so it propagates through
the current async/thread context without touching function signatures.
"""
from __future__ import annotations

import contextlib
import json
import sys
import time
import uuid
from contextvars import ContextVar
from typing import Any, Iterator

_TURN_ID: ContextVar[str] = ContextVar("radiobox_turn_id", default="")

COMPONENT = "satellite"


def new_turn_id() -> str:
    """Generate a fresh UUID v4 string."""
    return str(uuid.uuid4())


def set_turn_id(turn_id: str) -> None:
    """Set the current turn ID for subsequent span() calls in this context."""
    _TURN_ID.set(turn_id)


def current_turn_id() -> str:
    """Return the current turn ID, or an empty string if not set."""
    return _TURN_ID.get()


@contextlib.contextmanager
def with_turn_id(turn_id: str) -> Iterator[None]:
    """Context manager that sets turn_id for the duration of the block."""
    token = _TURN_ID.set(turn_id)
    try:
        yield
    finally:
        _TURN_ID.reset(token)


@contextlib.contextmanager
def span(stage: str, attrs: dict[str, Any] | None = None) -> Iterator[dict[str, Any]]:
    """Context manager that emits a radiobox.span/v1 JSON line on exit.

    Yields the mutable attrs dict so callers can record measurements taken
    during the timed block (e.g. ``with span("x") as a: a["k"] = v``).
    ``ok`` is ``True`` if the block completes without raising; ``False``
    if an exception propagates out. A block that fails without raising
    can set ``attrs["ok"] = False``; the reserved ``ok`` key is popped
    from attrs and overrides the success flag (an exception still wins).
    """
    t_start_unix_ns = time.time_ns()
    mono_start = time.monotonic()
    turn_id = _TURN_ID.get()
    ok = False
    extra_attrs: dict[str, Any] = dict(attrs or {})
    try:
        yield extra_attrs
        ok = bool(extra_attrs.pop("ok", True))
    except Exception:
        ok = False
        raise
    finally:
        if not ok:
            extra_attrs.pop("ok", None)
        dur_ms = int((time.monotonic() - mono_start) * 1000)
        _emit(stage, t_start_unix_ns, dur_ms, ok, turn_id, extra_attrs)


def _emit(
    stage: str,
    t_start_unix_ns: int,
    dur_ms: int,
    ok: bool,
    turn_id: str,
    attrs: dict[str, Any],
) -> None:
    ts = _ns_to_iso(t_start_unix_ns)
    record = {
        "ts": ts,
        "schema": "radiobox.span/v1",
        "turn_id": turn_id,
        "component": COMPONENT,
        "stage": stage,
        "t_start_unix_ns": t_start_unix_ns,
        "dur_ms": dur_ms,
        "ok": ok,
        "attrs": attrs,
    }
    print(json.dumps(record), file=sys.stderr, flush=True)


def _ns_to_iso(ns: int) -> str:
    """Format a nanosecond Unix timestamp as ISO-8601 with nanosecond precision."""
    secs = ns // 1_000_000_000
    subsec_ns = ns % 1_000_000_000
    import datetime
    dt = datetime.datetime.fromtimestamp(secs, tz=datetime.timezone.utc)
    return dt.strftime(f"%Y-%m-%dT%H:%M:%S.{subsec_ns:09d}Z")
