"""Wake-clips receiver — HTTP PUT sink for the satellite's wake-clip spool.

The Pi's wakeword service (satellite/src/wake_clips.py) PUTs one WAV per wake
detection to  PUT /wake-clips/<name>.wav . Clips land date-partitioned on the
radiobox-logs share, next to the span archive:

    /clips/date=YYYY-MM-DD/<name>.wav

The partition date comes from the filename's leading UTC timestamp
(<YYYYMMDD>T...Z_<turn_id>_c<confidence>.wav) so a clip retried after a NAS
outage still files under the day it was recorded, not the day it uploaded.

Same LAN-only/no-auth posture as Loki (see README.md). Pruning: partitions
older than RETENTION_DAYS are removed on a daily sweep, mirroring the span
exporter's retention.

Stdlib only — no pip installs, so the image build needs no network beyond the
base layer (same rationale as span-export's baked image).
"""
from __future__ import annotations

import logging
import os
import re
import shutil
import tempfile
import threading
import time
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

logging.basicConfig(level=logging.INFO, format="[wake-clips] %(message)s")
LOG = logging.getLogger("wake-clips")

CLIPS_DIR = Path(os.environ.get("CLIPS_DIR", "/clips"))
PORT = int(os.environ.get("PORT", "3200"))
RETENTION_DAYS = int(os.environ.get("RETENTION_DAYS", "90"))
# 16 kHz mono int16 ≈ 32 KB/s; the satellite sends preroll (≤1 s) + capture
# window (≤4 s), so a genuine clip is well under 1 MB. 10 MB is a sanity cap.
MAX_CLIP_BYTES = int(os.environ.get("MAX_CLIP_BYTES", str(10 * 1024 * 1024)))
# Clips must be readable by the unprivileged account the corpus pull uses;
# the receiver itself runs as root in-container. See test_wake_clips_receiver.
CLIP_MODE = 0o644

# <UTC ts>_<turn_id>_c<confidence>.wav — the satellite's spool filename. The
# strict match doubles as path-traversal protection (no separators, no dots
# beyond the suffix).
NAME_RE = re.compile(
    r"^(?P<date>\d{8})T\d{6}Z_[A-Za-z0-9-]+_c[0-9.]+\.wav$"
)


def prune_old_partitions() -> None:
    cutoff = (
        datetime.now(timezone.utc) - timedelta(days=RETENTION_DAYS)
    ).strftime("%Y-%m-%d")
    for d in sorted(CLIPS_DIR.glob("date=*")):
        day = d.name.removeprefix("date=")
        # YYYY-MM-DD sorts lexically == chronologically.
        if day < cutoff:
            LOG.info("pruning %s (older than %dd cutoff %s)", d, RETENTION_DAYS, cutoff)
            shutil.rmtree(d, ignore_errors=True)


def prune_loop() -> None:
    while True:
        try:
            prune_old_partitions()
        except OSError as err:
            LOG.warning("prune failed: %s", err)
        time.sleep(24 * 3600)


class Handler(BaseHTTPRequestHandler):
    def do_PUT(self) -> None:  # noqa: N802 - http.server API
        name = self.path.rstrip("/").rsplit("/", 1)[-1]
        m = NAME_RE.match(name)
        if m is None:
            self._respond(400, f"bad clip name: {name!r}")
            return
        length = int(self.headers.get("Content-Length") or 0)
        if length <= 0 or length > MAX_CLIP_BYTES:
            self._respond(413, f"bad Content-Length: {length}")
            return
        body = self.rfile.read(length)
        if body[:4] != b"RIFF":
            self._respond(400, "not a WAV")
            return

        raw = m.group("date")
        day = f"{raw[0:4]}-{raw[4:6]}-{raw[6:8]}"
        dest_dir = CLIPS_DIR / f"date={day}"
        dest = dest_dir / name
        try:
            dest_dir.mkdir(parents=True, exist_ok=True)
            # Atomic land: a reader (DuckDB/rsync/labelling script) never
            # sees a half-written WAV.
            with tempfile.NamedTemporaryFile(
                dir=dest_dir, delete=False
            ) as tmp:
                tmp.write(body)
            # NamedTemporaryFile creates at 0600 and os.replace preserves the
            # mode, so without this every clip lands root-only and the corpus
            # pull (tools/turn_audit, tar-over-ssh as an unprivileged account)
            # cannot read it. Same LAN-only/no-auth posture as the rest of the
            # share, so 0644 is the intended mode, not a loosening.
            os.chmod(tmp.name, CLIP_MODE)
            os.replace(tmp.name, dest)
        except OSError as err:
            self._respond(500, f"write failed: {err}")
            return
        LOG.info("stored %s (%d bytes)", dest, len(body))
        self._respond(201, "created")

    def do_GET(self) -> None:  # noqa: N802 - health probe
        if self.path in ("/ready", "/health"):
            self._respond(200, "ok")
        else:
            self._respond(404, "PUT /wake-clips/<name>.wav")

    def _respond(self, code: int, msg: str) -> None:
        if code >= 400:
            LOG.warning("%d %s (%s)", code, msg, self.path)
        body = (msg + "\n").encode()
        self.send_response(code)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, fmt, *args):  # quiet the default per-request stderr
        pass


def main() -> None:
    CLIPS_DIR.mkdir(parents=True, exist_ok=True)
    threading.Thread(target=prune_loop, daemon=True).start()
    LOG.info(
        "listening on :%d, archive=%s, retention=%dd", PORT, CLIPS_DIR, RETENTION_DAYS
    )
    ThreadingHTTPServer(("0.0.0.0", PORT), Handler).serve_forever()


if __name__ == "__main__":
    main()
