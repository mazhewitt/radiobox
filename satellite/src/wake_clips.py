"""Wake-clip spool + NAS uploader (wake-clip-corpus).

Every wake detection saves the audio the detector fired on — preroll (which
contains the wake phrase) plus the first capture window — as a WAV in a local
spool directory, then uploads it to the NAS wake-clips receiver
(deploy/nas/loki-grafana, `wake-clips` service) via HTTP PUT and deletes the
local copy on success. Failed uploads stay in the spool for retry on the next
save; the spool is byte-bounded (oldest pruned first) so a NAS outage can
never fill the Pi's SD card.

Filenames carry the UTC timestamp, turn_id, and wake confidence
(`<ts>_<turn_id>_c<conf>.wav`) so clips join the span archive on turn_id —
that join plus the 20s-follow-up heuristic auto-labels the corpus for
wake-model evaluation.

Everything here is best-effort: clip persistence must never break a voice
turn, so all failure paths log and return rather than raise.
"""
from __future__ import annotations

import io
import logging
import os
import threading
import time
import wave
from dataclasses import dataclass, field
from pathlib import Path

import numpy as np
import requests

LOG = logging.getLogger("radiobox.wake_clips")

SAMPLE_RATE = 16000
DEFAULT_MAX_SPOOL_MB = 100
UPLOAD_TIMEOUT_S = 10.0


@dataclass
class ClipSpool:
    spool_dir: Path
    upload_url: str = ""
    max_spool_bytes: int = DEFAULT_MAX_SPOOL_MB * 1024 * 1024
    _lock: threading.Lock = field(
        default_factory=threading.Lock, repr=False, compare=False
    )

    def save(
        self,
        *,
        preroll: np.ndarray,
        captured: list[np.ndarray],
        turn_id: str,
        confidence: float,
    ) -> Path | None:
        """Write one clip WAV to the spool. Returns the path, or None if
        there was nothing to write or the write failed."""
        parts = [p for p in [preroll, *captured] if p is not None and p.size]
        if not parts:
            return None
        samples = np.concatenate(parts)

        ts = time.strftime("%Y%m%dT%H%M%SZ", time.gmtime())
        name = f"{ts}_{turn_id}_c{confidence:.4f}.wav"
        path = self.spool_dir / name
        try:
            with self._lock:
                self.spool_dir.mkdir(parents=True, exist_ok=True)
                buf = io.BytesIO()
                with wave.open(buf, "wb") as wav:
                    wav.setnchannels(1)
                    wav.setsampwidth(2)
                    wav.setframerate(SAMPLE_RATE)
                    wav.writeframes(samples.astype(np.int16).tobytes())
                path.write_bytes(buf.getvalue())
                self._prune_locked()
        except OSError as err:
            LOG.warning("wake_clips.save failed path=%s: %s", path, err)
            return None
        LOG.info(
            "wake_clips.saved clip=%s bytes=%d", name, path.stat().st_size
        )
        return path

    def save_async(
        self,
        *,
        preroll: np.ndarray,
        captured: list[np.ndarray],
        turn_id: str,
        confidence: float,
    ) -> None:
        """Save on the caller's thread (cheap: one WAV write), then upload
        the whole spool backlog on a daemon thread so the capture loop is
        never blocked on the network."""
        # Copy the arrays before handing off: the capture loop reuses its
        # frame buffers, and `captured` may be mutated by the caller after
        # this returns.
        preroll = np.array(preroll, dtype=np.int16, copy=True)
        captured = [np.array(c, dtype=np.int16, copy=True) for c in captured]
        if (
            self.save(
                preroll=preroll,
                captured=captured,
                turn_id=turn_id,
                confidence=confidence,
            )
            is None
        ):
            return
        if self.upload_url:
            threading.Thread(target=self.upload_pending, daemon=True).start()

    def upload_pending(self) -> None:
        """PUT every spooled clip to the NAS receiver; delete on success,
        keep for retry on any failure. No-op without an upload_url."""
        if not self.upload_url:
            return
        try:
            pending = sorted(self.spool_dir.glob("*.wav"))
        except OSError:
            return
        for path in pending:
            try:
                data = path.read_bytes()
            except OSError:
                continue
            url = f"{self.upload_url.rstrip('/')}/{path.name}"
            try:
                resp = requests.put(
                    url,
                    data=data,
                    timeout=UPLOAD_TIMEOUT_S,
                    headers={"Content-Type": "audio/wav"},
                )
                resp.raise_for_status()
            except requests.RequestException as err:
                LOG.warning(
                    "wake_clips.upload failed clip=%s (kept for retry): %s",
                    path.name,
                    err,
                )
                # The receiver is down/unreachable — later clips will fail
                # the same way; stop early and retry the backlog next save.
                return
            try:
                path.unlink()
            except OSError:
                pass
            LOG.info("wake_clips.uploaded clip=%s", path.name)

    def _prune_locked(self) -> None:
        """Drop oldest clips until the spool fits max_spool_bytes. Caller
        holds _lock."""
        clips = sorted(
            self.spool_dir.glob("*.wav"), key=lambda p: p.name
        )
        total = 0
        sizes = {}
        for p in clips:
            try:
                sizes[p] = p.stat().st_size
            except OSError:
                sizes[p] = 0
            total += sizes[p]
        for p in clips:
            if total <= self.max_spool_bytes:
                break
            try:
                p.unlink()
                LOG.info("wake_clips.pruned clip=%s (spool over budget)", p.name)
            except OSError:
                continue
            total -= sizes[p]


def from_env() -> ClipSpool | None:
    """Build a ClipSpool from RADIOBOX_WAKE_CLIPS_* env vars, or None when
    RADIOBOX_WAKE_CLIPS_DIR is unset/empty (feature disabled — the dev VMs
    have no NAS and don't need a corpus)."""
    spool_dir = os.environ.get("RADIOBOX_WAKE_CLIPS_DIR", "").strip()
    if not spool_dir:
        return None
    max_mb = int(
        os.environ.get("RADIOBOX_WAKE_CLIPS_MAX_MB", str(DEFAULT_MAX_SPOOL_MB))
    )
    return ClipSpool(
        spool_dir=Path(spool_dir),
        upload_url=os.environ.get("RADIOBOX_WAKE_CLIPS_URL", "").strip(),
        max_spool_bytes=max_mb * 1024 * 1024,
    )
