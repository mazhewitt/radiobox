#!/usr/bin/env python3
"""Container liveness probe for radiobox-airplay (pipewire-airplay-zones §2.8).

The sidecar is healthy iff its HTTP control surface answers `GET /status`.
Invoked as the Quadlet `HealthCmd` by path (NO args/quotes) — Quadlet's HealthCmd
quote-parsing mangles a nested-quote `python3 -c "..."` one-liner (drops the
closing quote → `/bin/sh: Unterminated quoted string`), so the probe lives here
and reads its target from the same env the container already has. The image is
python:3.13-slim (no curl/wget), so this uses the stdlib only.
"""
import os
import sys
import urllib.request

host = os.environ.get("RADIOBOX_AIRPLAY_HTTP_HOST", "127.0.0.1")
port = os.environ.get("RADIOBOX_AIRPLAY_HTTP_PORT", "8730")

try:
    # urlopen raises on a non-200 or a connection failure → non-zero exit.
    urllib.request.urlopen(f"http://{host}:{port}/status", timeout=5)
except Exception as exc:  # noqa: BLE001 — any failure is an unhealthy verdict
    print(f"radiobox-airplay healthcheck failed: {exc}", file=sys.stderr)
    sys.exit(1)
