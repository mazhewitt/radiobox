"""Minimal Loki client: query_range for span/log join, push for the daily
metrics synthetic stream.

Loki API: no auth (LAN-only). query_range wants unix-**nanosecond**
start/end. Every push stream needs its own labels; the metrics stream uses
job="radiobox-turn-audit" (distinct from job="systemd-journal", the real
journal streams) so it can never collide with real logs.
"""
from __future__ import annotations

import time
from dataclasses import dataclass
from typing import Any

import requests

DEFAULT_LOKI_URL = "http://192.168.1.9:3100"
METRICS_JOB_LABEL = "radiobox-turn-audit"
QUERY_TIMEOUT_S = 30.0
PUSH_TIMEOUT_S = 10.0
# This NAS Loki instance caps query_range at 5000 entries
# (max_entries_limit_per_query); requesting more is a 400, not a
# server-side clamp.
MAX_QUERY_LIMIT = 5000


@dataclass(frozen=True)
class LogLine:
    ts_ns: int
    line: str
    labels: dict[str, str]


class LokiClient:
    def __init__(self, base_url: str = DEFAULT_LOKI_URL, *, session: Any = None):
        self.base_url = base_url.rstrip("/")
        self._session = session or requests

    def query_range(
        self,
        query: str,
        *,
        start_ns: int,
        end_ns: int,
        limit: int = MAX_QUERY_LIMIT,
    ) -> list[LogLine]:
        """Run a LogQL query_range and flatten the result into a
        chronologically-sorted list of LogLine."""
        resp = self._session.get(
            f"{self.base_url}/loki/api/v1/query_range",
            params={
                "query": query,
                "start": str(start_ns),
                "end": str(end_ns),
                "limit": str(limit),
            },
            timeout=QUERY_TIMEOUT_S,
        )
        resp.raise_for_status()
        payload = resp.json()
        out: list[LogLine] = []
        for stream in payload.get("data", {}).get("result", []):
            labels = dict(stream.get("stream", {}))
            for ts_str, line in stream.get("values", []):
                out.append(LogLine(ts_ns=int(ts_str), line=line, labels=labels))
        out.sort(key=lambda l: l.ts_ns)
        return out

    def push_line(
        self,
        line: str,
        *,
        labels: dict[str, str],
        ts_ns: int | None = None,
    ) -> None:
        """Push a single log line as its own stream to Loki."""
        ts_ns = ts_ns if ts_ns is not None else time.time_ns()
        body = {
            "streams": [
                {
                    "stream": labels,
                    "values": [[str(ts_ns), line]],
                }
            ]
        }
        resp = self._session.post(
            f"{self.base_url}/loki/api/v1/push",
            json=body,
            timeout=PUSH_TIMEOUT_S,
        )
        resp.raise_for_status()
