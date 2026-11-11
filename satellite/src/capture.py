"""Mic capture for the wake-word service.

Owns the audio frame geometry, the self-healing ALSA capture generator and its
fixture counterpart, the live capture queue flush, and the AEC residual
accumulator. Split out of ``wakeword.py``; behaviour is unchanged.
"""
from __future__ import annotations

import logging
import math
import queue
import threading
import time
import wave
from pathlib import Path
from typing import Iterator

import numpy as np
import sounddevice as sd

LOG = logging.getLogger("radiobox.wakeword")


SAMPLE_RATE = 16000
# 80 ms at 16 kHz; OpenWakeWord recommends this chunk size for its predict() loop.
FRAME_SAMPLES = 1280
FRAME_BYTES = FRAME_SAMPLES * 2
# Frame duration in milliseconds (FRAME_SAMPLES / SAMPLE_RATE * 1000).
FRAME_MS = (FRAME_SAMPLES * 1000) // SAMPLE_RATE  # 80
# silero v5 is fixed at 512 samples per chunk at 16 kHz (32 ms).
VAD_CHUNK_SAMPLES = 512
VAD_CHUNK_MS = (VAD_CHUNK_SAMPLES * 1000) // SAMPLE_RATE  # 32


# --- Capture-loop self-healing (self-healing-unattended-operation epic) ------
# Bounded wait for the next captured chunk. Short relative to
# FREEZE_THRESHOLD_MS so in-process stream-reopen wins the race against the
# container watchdog under a transient xrun/stall. Tuned on UTM/Pi (design O2).
READ_TIMEOUT_S = 1.5
# Reopen back-off when the capture stream stalls or fails to open. Reset to the
# initial value as soon as a stream delivers a chunk; grows (capped) while the
# device stays unavailable so a genuinely-absent device does not busy-loop.
REOPEN_BACKOFF_INITIAL_S = 0.5
REOPEN_BACKOFF_MAX_S = 10.0


# dBFS floor applied when the R-channel window contains only digital silence
# (mean_sq == 0), preventing log10(0) which would return −inf.
AEC_RESIDUAL_FLOOR_DBFS: float = -120.0


class _AecResidualAccumulator:
    """Rolling sum-of-squares accumulator for the AEC residual (R) channel.

    Updated inside the PortAudio callback; read by residual_rms_dbfs().
    """

    def __init__(self) -> None:
        self.sum_sq: float = 0.0
        self.count: int = 0
        self.has_data: bool = False

    def add(self, samples: np.ndarray) -> None:
        """Fold int16 samples into the rolling accumulator."""
        self.sum_sq += float(np.sum(samples.astype(np.float64) ** 2))
        self.count += len(samples)
        self.has_data = True

    def reset(self) -> None:
        self.sum_sq = 0.0
        self.count = 0
        self.has_data = False


# Module-level accumulator — shared between the PortAudio callback thread and
# the main loop.  Access is non-atomic but the worst case is a slightly stale
# window boundary, which is acceptable for a diagnostic metric.
_aec_residual = _AecResidualAccumulator()


def residual_rms_dbfs() -> float | None:
    """Return the dBFS RMS of the AEC residual window and reset the accumulator.

    Returns None when hardware_aec is False (no stereo capture has run) so the
    caller can suppress log emission on mono hosts.

    Applies AEC_RESIDUAL_FLOOR_DBFS (−120 dB) when the window is digitally
    silent (mean_sq == 0) to avoid log10(0).
    """
    # Snapshot the three fields in a single statement so a concurrent
    # callback's two-store add() (writes sum_sq then count) cannot leave us
    # with an inflated sum_sq paired with a stale count for this RMS read.
    sum_sq, count, has_data = (
        _aec_residual.sum_sq,
        _aec_residual.count,
        _aec_residual.has_data,
    )
    if not has_data:
        return None
    _aec_residual.reset()
    if count == 0 or sum_sq == 0.0:
        return AEC_RESIDUAL_FLOOR_DBFS
    mean_sq = sum_sq / count
    rms = math.sqrt(mean_sq)
    return 20.0 * math.log10(rms / 32768.0)


# Holder for the live capture queue so the wake loop can flush audio that
# buffered DURING an in-flight turn (reify-conversation-entity task 4.1).
# Without this, an impatient user re-asking while a turn is dispatched leaves
# their audio sitting in the drop-oldest queue; once the turn returns the loop
# drains it and it replays as a "ghost wake" → a second turn → two overlapping
# responses. Set by the live `alsa_frames` source; stays `None` in fixture
# mode (the flush is then a safe no-op).
_capture_queue: "queue.Queue | None" = None


class _CaptureBacklog:
    """Samples the live generator has dequeued but not yet yielded (the rest
    of its current chunk). Kept on an object the flush can reach so a flush
    WITH a sink takes them too: they precede the queued chunks in time, so a
    sink that skipped them would get the audio out of order."""

    def __init__(self) -> None:
        self.buf = np.empty(0, dtype=np.int16)


_capture_backlog: "_CaptureBacklog | None" = None


def flush_capture_queue(sink=None) -> int:
    """Drain and discard every frame currently buffered in the live capture
    queue. Returns the count dropped. Called from the per-turn cleanup so
    audio captured during the just-finished turn cannot replay as a ghost
    wake. Frames that arrive AFTER the flush (a genuine new wake spoken once
    the turn is over) are unaffected — the queue keeps filling normally.

    With ``sink`` (a pending wake-clip tail,
    .scratch/satellite-post-wake-endpointing/01), the dropped audio is handed
    to ``sink`` in capture order -- the generator's unyielded remainder
    first (it is dropped too, so the detector still resumes on post-flush
    audio only), then each queued chunk -- so the clip tail has no splice.
    Without a sink the remainder is left alone, exactly as before."""
    q = _capture_queue
    if q is None:
        return 0
    if sink is not None:
        backlog = _capture_backlog
        if backlog is not None and backlog.buf.size:
            sink(backlog.buf)
            backlog.buf = np.empty(0, dtype=np.int16)
    dropped = 0
    while True:
        try:
            chunk = q.get_nowait()
            dropped += 1
        except queue.Empty:
            break
        if sink is not None:
            sink(chunk)
    if dropped:
        LOG.info(
            "capture flush: dropped %d buffered frame(s) post-turn (ghost-wake guard)",
            dropped,
        )
    return dropped


def alsa_frames(device: str, *, hardware_aec: bool = False) -> Iterator[np.ndarray]:
    """Yield FRAME_SAMPLES-sized int16 mono frames from the given capture device.

    When hardware_aec=True, the stream is opened in stereo (channels=2). The
    L channel is yielded unchanged; the R channel (AEC residual) is folded into
    the module-level _aec_residual accumulator so residual_rms_dbfs() can
    surface it on the periodic logging cadence.
    """
    q: queue.Queue[np.ndarray] = queue.Queue(maxsize=64)
    # Publish the live queue so the wake loop can flush it after each turn
    # (ghost-wake guard). One queue per generator instance for its lifetime.
    global _capture_queue, _capture_backlog
    _capture_queue = q
    backlog = _CaptureBacklog()
    _capture_backlog = backlog
    n_channels = 2 if hardware_aec else 1
    # Set by the callback when PortAudio reports an overflow/xrun status. The
    # consumer reacts by tearing down and reopening the stream rather than
    # only logging it — a raised status precedes the 100%-CPU native wedge
    # seen on the shared XVF3800 under loud playback.
    status_flag = threading.Event()

    def _callback(indata, frames, time_info, status):
        if status:
            LOG.warning("input stream status: %s", status)
            status_flag.set()
        # Fold R channel into the rolling residual accumulator (stereo only).
        # Done before the L-channel queue put so callers that immediately read
        # the accumulator after consuming a frame see up-to-date R-channel data.
        if hardware_aec:
            _aec_residual.add(indata[:, 1])
        # Copy L channel to detach from the PortAudio callback buffer.
        samples = indata[:, 0].copy()
        try:
            q.put_nowait(samples)
        except queue.Full:
            # Drop oldest queued chunk to keep the callback non-blocking.
            try:
                q.get_nowait()
            except queue.Empty:
                pass
            q.put_nowait(samples)

    # "default" is meaningful on Linux/ALSA but unknown on macOS CoreAudio;
    # passing None lets PortAudio pick the host API's default input device.
    sd_device = None if not device or device == "default" else device

    reopen_backoff = REOPEN_BACKOFF_INITIAL_S
    first_open = True

    # Outer loop owns the stream lifecycle: (re)open, consume until a stall or
    # status flag, tear down, back off, reopen. The detect loop never exits and
    # the process never needs a restart to recover a stalled capture device.
    while True:
        if not first_open:
            # Rate-limit reopen attempts so a permanently-absent device does
            # not busy-loop. Reset to the initial back-off once a stream
            # actually delivers a chunk (below).
            time.sleep(reopen_backoff)
            reopen_backoff = min(reopen_backoff * 2, REOPEN_BACKOFF_MAX_S)
        first_open = False
        status_flag.clear()

        # A reopen is a discontinuity. Discard any partial frame and any chunks
        # the dying stream's callback queued (including the overflow-era frame
        # that set the status flag) so the fresh stream does not splice stale
        # samples into the first post-reopen frame.
        backlog.buf = np.empty(0, dtype=np.int16)
        while True:
            try:
                q.get_nowait()
            except queue.Empty:
                break

        LOG.info(
            "opening capture device %r @ %d Hz (sounddevice=%r)",
            device, SAMPLE_RATE, sd_device,
        )
        try:
            with sd.InputStream(
                device=sd_device,
                samplerate=SAMPLE_RATE,
                channels=n_channels,
                dtype="int16",
                # Let PortAudio/ALSA choose callback block sizes and prefer
                # higher buffering to reduce overflow risk in virtualized
                # audio paths.
                blocksize=0,
                latency="high",
                callback=_callback,
            ):
                while True:
                    if status_flag.is_set():
                        LOG.warning(
                            "capture overflow/xrun status flagged; "
                            "reopening capture stream"
                        )
                        break
                    try:
                        chunk = q.get(timeout=READ_TIMEOUT_S)
                    except queue.Empty:
                        LOG.warning(
                            "no capture frames within %.1fs; "
                            "reopening capture stream",
                            READ_TIMEOUT_S,
                        )
                        break
                    # A delivered chunk means the stream is healthy: reset the
                    # reopen back-off so the next genuine stall starts fresh.
                    reopen_backoff = REOPEN_BACKOFF_INITIAL_S
                    # The not-yet-yielded samples live on `backlog` (not a
                    # local) so a sink-carrying flush can take them while
                    # this generator is suspended at the yield.
                    if backlog.buf.size:
                        chunk = np.concatenate((backlog.buf, chunk))
                    backlog.buf = chunk
                    while backlog.buf.size >= FRAME_SAMPLES:
                        frame = backlog.buf[:FRAME_SAMPLES]
                        backlog.buf = backlog.buf[FRAME_SAMPLES:]
                        yield frame
        except Exception as exc:  # noqa: BLE001 - reopen on any stream error
            LOG.warning(
                "capture stream error (%s); reopening after back-off", exc
            )


def fixture_frames(path: Path) -> Iterator[np.ndarray]:
    """Yield FRAME_SAMPLES-sized int16 mono frames from a 16 kHz mono WAV file."""
    LOG.info("opening fixture WAV %s", path)
    with wave.open(str(path), "rb") as wav:
        if wav.getframerate() != SAMPLE_RATE:
            raise RuntimeError(
                f"fixture sample rate {wav.getframerate()} != required {SAMPLE_RATE}"
            )
        if wav.getnchannels() != 1:
            raise RuntimeError(
                f"fixture must be mono; got {wav.getnchannels()} channels"
            )
        if wav.getsampwidth() != 2:
            raise RuntimeError(
                f"fixture must be int16; got {wav.getsampwidth() * 8}-bit"
            )
        while True:
            raw = wav.readframes(FRAME_SAMPLES)
            if len(raw) < FRAME_BYTES:
                return
            yield np.frombuffer(raw, dtype=np.int16)
