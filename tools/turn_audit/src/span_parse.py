"""Parsers for the two `radiobox.span/v1` line formats plus the two
non-span orchestrator log lines the classifier also needs.

Satellite units (radiobox-wakeword, resolver) emit bare JSON spans: the
first non-whitespace character of the line is `{`. The Rust orchestrator
emits the same schema but as a `tracing` line — human prefix (timestamp,
level, target, message) followed by the JSON payload, e.g.:

    2026-07-24T18:06:05.213340Z  INFO radiobox_orchestrator::http::listen: ...

In practice, lines pulled straight from journald/Loki for the orchestrator
have come through as bare JSON too (journald appears to already separate
the payload), but a raw terminal capture can carry a `tracing`-style prefix
and/or ANSI colour codes ahead of the JSON. Rather than special-case by
component, both formats are handled the same way: find the first `{` in
the line, strip everything before it, then parse from there. Lines with no
`{` at all are not spans.
"""
from __future__ import annotations

import json
import re
from dataclasses import dataclass, field
from typing import Any

# Matches ANSI SGR escape sequences (colour codes), which may prefix a
# tracing line when captured from a real terminal rather than journald.
_ANSI_RE = re.compile(r"\x1b\[[0-9;]*m")

SPAN_SCHEMA = "radiobox.span/v1"


@dataclass(frozen=True)
class Span:
    schema: str
    turn_id: str
    component: str
    stage: str
    t_start_unix_ns: int
    dur_ms: int | float
    ok: bool
    attrs: dict[str, Any] = field(default_factory=dict)


def parse_span_line(line: str) -> Span | None:
    """Parse one log line as a `radiobox.span/v1` record.

    Returns None for lines that aren't spans (no embedded JSON object, JSON
    that doesn't parse, or JSON that isn't a span-schema record) rather than
    raising -- callers stream arbitrary log lines and most of them aren't
    spans at all.
    """
    if not line:
        return None
    stripped = _ANSI_RE.sub("", line).strip()
    brace = stripped.find("{")
    if brace < 0:
        return None
    payload = stripped[brace:]
    try:
        obj = json.loads(payload)
    except json.JSONDecodeError:
        return None
    if not isinstance(obj, dict) or obj.get("schema") != SPAN_SCHEMA:
        return None
    try:
        return Span(
            schema=obj["schema"],
            turn_id=obj.get("turn_id", ""),
            component=obj.get("component", ""),
            stage=obj.get("stage", ""),
            t_start_unix_ns=int(obj.get("t_start_unix_ns", 0)),
            dur_ms=obj.get("dur_ms", 0),
            ok=bool(obj.get("ok", False)),
            attrs=dict(obj.get("attrs") or {}),
        )
    except (KeyError, TypeError, ValueError):
        return None


# --- non-span orchestrator log lines -------------------------------------
#
# "[listen] post-ASR transcript ready source=wakeword raw_transcript=...
#  stripped_transcript=... stripped=false [stripped_fuzzy=false
#  fuzzy_removed=...]"
# "[router] turn routed route_path="picker_routed" picker_pick="bbc"
#  picker_kind="classifier" skill="bbc" latency_ms=690"
#
# Both are `key=value` tails after a fixed `[tag] message` prefix. Values
# are either bare (run to the next ` key=` or end of line) or double-quoted
# (tracing's default quoting for string fields). Neither line carries
# turn_id -- callers correlate by timestamp proximity to the turn's spans.

_KV_RE = re.compile(r'(\w+)=("(?:[^"\\]|\\.)*"|\S.*?)(?=\s+\w+=|$)')


def _parse_kv_tail(text: str) -> dict[str, str]:
    out: dict[str, str] = {}
    for key, raw in _KV_RE.findall(text):
        val = raw.strip()
        if val.startswith('"') and val.endswith('"') and len(val) >= 2:
            val = val[1:-1]
        out[key] = val
    return out


def parse_post_asr_line(line: str) -> dict[str, str] | None:
    """Parse a `[listen] post-ASR transcript ready` line into its fields.

    Returns None if the line doesn't contain that marker.
    """
    clean = _ANSI_RE.sub("", line)
    idx = clean.find("[listen] post-ASR transcript ready")
    if idx < 0:
        return None
    tail = clean[idx + len("[listen] post-ASR transcript ready") :]
    return _parse_kv_tail(tail)


def parse_router_line(line: str) -> dict[str, str] | None:
    """Parse a `[router] turn routed` line into its fields.

    Returns None if the line doesn't contain that marker.
    """
    clean = _ANSI_RE.sub("", line)
    idx = clean.find("[router] turn routed")
    if idx < 0:
        return None
    tail = clean[idx + len("[router] turn routed") :]
    return _parse_kv_tail(tail)
