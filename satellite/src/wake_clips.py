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
# Mic audio kept past the end of capture window 1 (either exit: no-speech bail
# or end-of-speech tail) so a longer grace / tail can be evaluated offline
# (.scratch/satellite-post-wake-endpointing/01). Clip-only: nothing waits on it.
CLIP_TAIL_MS = 1500


def _riff_info_comment(text: str) -> bytes:
    """A RIFF ``LIST``/``INFO`` chunk holding one ``ICMT`` comment."""
    body = text.encode("ascii") + b"\0"
    if len(body) % 2:
        body += b"\0"
    icmt = b"ICMT" + len(body).to_bytes(4, "little") + body
    payload = b"INFO" + icmt
    return b"LIST" + len(payload).to_bytes(4, "little") + payload


def _append_chunk(wav_bytes: bytes, chunk: bytes) -> bytes:
    """Append a chunk after ``data`` and fix the RIFF size; WAV readers skip
    unknown chunks, so the audio is untouched."""
    out = wav_bytes + chunk
    return out[:4] + (len(out) - 8).to_bytes(4, "little") + out[8:]


@dataclass
class _PendingTailClip:
    preroll: np.ndarray
    captured: list[np.ndarray]
    turn_id: str
    confidence: float
    tail_samples: int
    tail: list[np.ndarray] = field(default_factory=list)
    have: int = 0


@dataclass
class ClipSpool:
    spool_dir: Path
    upload_url: str = ""
    max_spool_bytes: int = DEFAULT_MAX_SPOOL_MB * 1024 * 1024
    _lock: threading.Lock = field(
        default_factory=threading.Lock, repr=False, compare=False
    )
    _pending: _PendingTailClip | None = field(
        default=None, repr=False, compare=False
    )

    def save(
        self,
        *,
        preroll: np.ndarray,
        captured: list[np.ndarray],
        turn_id: str,
        confidence: float,
        tail: np.ndarray | None = None,
    ) -> Path | None:
        """Write one clip WAV to the spool. Returns the path, or None if
        there was nothing to write or the write failed.

        With ``tail`` (audio after window 1 ended), the clip is preroll +
        captured + tail and carries a LIST/INFO ICMT comment
        ``window1_end_samples=N;window1_end_ms=M;tail_ms=T`` (offsets from
        clip start) so offline analysis can find where window 1 closed."""
        parts = [p for p in [preroll, *captured] if p is not None and p.size]
        window1_end = int(sum(p.size for p in parts))
        if tail is not None and tail.size:
            parts.append(tail)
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
                data = buf.getvalue()
                if tail is not None:
                    tail_n = int(tail.size)
                    data = _append_chunk(
                        data,
                        _riff_info_comment(
                            f"window1_end_samples={window1_end};"
                            f"window1_end_ms={window1_end * 1000 // SAMPLE_RATE};"
                            f"tail_ms={tail_n * 1000 // SAMPLE_RATE}"
                        ),
                    )
                path.write_bytes(data)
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
        tail: np.ndarray | None = None,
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
                tail=tail,
            )
            is None
        ):
            return
        if self.upload_url:
            threading.Thread(target=self.upload_pending, daemon=True).start()

    # --- clip tail (.scratch/satellite-post-wake-endpointing/01) ---------
    #
    # Tail source: the frames the satellite reads ANYWAY after window 1 --
    # window 2 / the follow-up window during the turn, then the detect loop
    # once it resumes (alsa dispatch runs off-thread) -- observed through
    # `tee_frames`, which wraps the one shared frame iterator. No second ALSA
    # read, and nothing (dispatch, late boop, window 2, ASR payload) waits:
    # the clip is written by whichever frame completes the tail.

    def begin_tail_clip(
        self,
        *,
        preroll: np.ndarray,
        captured: list[np.ndarray],
        turn_id: str,
        confidence: float,
        tail_ms: int = CLIP_TAIL_MS,
    ) -> None:
        """Stage a clip whose tail is filled by the next ``tail_ms`` of
        frames fed through ``feed_tail``. A still-pending clip is flushed
        first with the partial tail it has."""
        self.flush_tail()
        self._pending = _PendingTailClip(
            preroll=np.array(preroll, dtype=np.int16, copy=True),
            captured=[np.array(c, dtype=np.int16, copy=True) for c in captured],
            turn_id=turn_id,
            confidence=confidence,
            tail_samples=SAMPLE_RATE * tail_ms // 1000,
        )
        if self._pending.tail_samples <= 0:
            self.flush_tail()

    def feed_tail(self, frame: np.ndarray) -> None:
        pending = self._pending
        if pending is None:
            return
        need = pending.tail_samples - pending.have
        piece = np.array(frame[:need], dtype=np.int16, copy=True)
        pending.tail.append(piece)
        pending.have += piece.size
        if pending.have >= pending.tail_samples:
            self.flush_tail()

    def pending_tail_sink(self):
        """``feed_tail`` while a clip tail is still filling, else None. The
        per-turn capture flush hands the audio it drops to this, so the tail
        has no gap where the ghost-wake guard discarded frames."""
        return self.feed_tail if self._pending is not None else None

    def flush_tail(self) -> None:
        """Save the pending clip with whatever tail it has collected."""
        pending, self._pending = self._pending, None
        if pending is None:
            return
        tail = (
            np.concatenate(pending.tail)
            if pending.tail
            else np.empty(0, dtype=np.int16)
        )
        self.save_async(
            preroll=pending.preroll,
            captured=pending.captured,
            turn_id=pending.turn_id,
            confidence=pending.confidence,
            tail=tail,
        )

    def tee_frames(self, frames):
        """Yield ``frames`` unchanged, feeding each to the pending clip tail.
        At end of stream a partial tail is flushed."""
        for frame in frames:
            self.feed_tail(frame)
            yield frame
        self.flush_tail()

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
