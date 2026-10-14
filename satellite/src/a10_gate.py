"""A10 line-in gate nudge over the LinkPlay HTTP API.

The kitchen A10's line-in is signal-sense gated (see `warmup`). For hours to
days at a time it goes "deaf": the -42 dBFS warm-up poke no longer opens the
gate, so the first boop/reply after a quiet spell is swallowed. Sending
`setPlayerCmd:resume` while the A10 sits stopped on line-in opens the gate
silently in under ~1 s, deaf spell or not (ear-confirmed 3/3 on 2026-10-18,
.scratch/wake-warmup-boop-race/02).

`nudge(cfg)` fires that from a daemon thread alongside the poke. It never
blocks the caller and never raises; each attempt logs one
`warmup.a10_nudge result=sent|skipped|error` line.
"""
from __future__ import annotations

import json
import logging
import ssl
import threading
import time
import urllib.request

import config

LOG = logging.getLogger("radiobox.wakeword")

# getPlayerStatus `mode` while the A10 is on line-in. Undocumented LinkPlay
# value, the only one seen since the gate investigation began (2026-07).
LINE_IN_MODE = "60"
_TIMEOUT_S = 1.5
# The A10 runs `securemode=1`: HTTPS on 443 with a self-signed cert.
_TLS = ssl._create_unverified_context()


def _base_url(host: str) -> str:
    host = host.strip().rstrip("/")
    return host if "://" in host else f"https://{host}"


def _get(base: str, command: str) -> str:
    url = f"{base}/httpapi.asp?command={command}"
    context = _TLS if url.startswith("https:") else None
    with urllib.request.urlopen(url, timeout=_TIMEOUT_S, context=context) as resp:
        return resp.read().decode("utf-8", "replace")


def _nudge(base: str) -> None:
    started = time.monotonic()

    def elapsed_ms() -> int:
        return int((time.monotonic() - started) * 1000)

    try:
        player = json.loads(_get(base, "getPlayerStatus"))
        status, mode = str(player.get("status")), str(player.get("mode"))
        # Already playing: the gate is open. Any other mode: `resume` would
        # unpause whatever the A10 last streamed by itself (Spotify Connect,
        # AirPlay straight to the A10) — never send it there.
        if status != "stop" or mode != LINE_IN_MODE:
            LOG.info(
                "warmup.a10_nudge result=skipped status=%s mode=%s ms=%d",
                status, mode, elapsed_ms(),
            )
            return
        reply = _get(base, "setPlayerCmd:resume").strip()
        LOG.info("warmup.a10_nudge result=sent reply=%s ms=%d", reply[:40], elapsed_ms())
    except Exception as err:  # best-effort: an offline A10 must not matter
        LOG.warning("warmup.a10_nudge result=error ms=%d err=%s", elapsed_ms(), err)


def nudge(cfg: "config.Config") -> threading.Thread | None:
    """Start the gate nudge in a daemon thread and return it (None when off)."""
    if not cfg.a10_gate_nudge_enabled or not cfg.a10_host:
        return None
    try:
        thread = threading.Thread(
            target=_nudge,
            args=(_base_url(cfg.a10_host),),
            daemon=True,
            name="radiobox-a10-nudge",
        )
        thread.start()
        return thread
    except Exception as err:
        LOG.warning("warmup.a10_nudge result=error err=%s", err)
        return None
