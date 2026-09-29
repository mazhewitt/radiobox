"""The live pipe-sink FIFO reader handed to pyatv: [WAV header || live FIFO].

Moved verbatim out of ``airplay_sidecar`` (architecture-debt-survey 10-A).
"""
from __future__ import annotations

import io
import os
import select
import struct
import time
from typing import TYPE_CHECKING, Callable, Optional

if TYPE_CHECKING:  # pragma: no cover — type hints only (no import cycle)
    from airplay_sidecar import Config


def _wav_header(sample_rate: int, channels: int, bits: int = 16) -> bytes:
    """A streaming WAV header for an effectively-infinite FIFO source.

    The pipe-sink emits raw PCM with no header; pyatv (miniaudio) sniffs format
    from a header. We prepend one with a large data-chunk size so the decoder
    keeps reading the live FIFO. A bare ``0xFFFFFFFF`` made stream_file return
    instantly (gate finding); ``0x7FFFFFFF`` is the validated large-but-valid
    size — confirmed alongside gate 1.6.
    """
    byte_rate = sample_rate * channels * bits // 8
    block_align = channels * bits // 8
    data_size = 0x7FFFFFFF
    return (
        b"RIFF" + struct.pack("<I", data_size + 36) + b"WAVE"
        + b"fmt " + struct.pack("<IHHIIHH", 16, 1, channels, sample_rate, byte_rate, block_align, bits)
        + b"data" + struct.pack("<I", data_size)
    )


class _FifoWavReader(io.BufferedIOBase):
    """A NON-blocking, NON-seekable BufferedIOBase: [WAV header || live FIFO].

    Two load-bearing properties (both found the hard way on UTM 2026-06-08, this
    combined path was never exercised by the separate feasibility gates):

    1. MUST be an ``io.BufferedIOBase``. pyatv's ``open_source`` routes a buffer
       by ``isinstance(source, io.BufferedIOBase)``: a real BufferedIOBase is read
       synchronously in miniaudio's decode thread; anything else lands in the
       StreamReader path that ``await``s ``read()`` — fatal for a sync read
       ("A coroutine object is required" → "failed to init decoder").

    2. ``read`` MUST NEVER block — it fills idle gaps with SILENCE. The pipe-sink
       only writes to the FIFO while content actually plays; between/at the start
       of a session the FIFO is empty. A blocking read stalls the decode thread,
       the AirPlay receiver's real-time clock underruns, and it desyncs (symptom:
       a short tone played "very short", a longer one "nothing"). Returning
       paced silence keeps the receiver fed, exactly like streaming a continuous
       file. pyatv's own bounded buffer (~0.5 s) throttles our read rate to
       real-time, so we don't pace ourselves beyond a short poll to avoid a spin.
    """

    CHUNK = 65536  # bound an unbounded read(-1)
    POLL_SECONDS = 0.05  # max wait for FIFO data before emitting a silence tick
    SILENCE_TICK = 8192  # bytes of silence per underrun tick (~46 ms @44.1k/2ch)

    def __init__(
        self,
        cfg: Config,
        on_audio: Optional[Callable[[], None]] = None,
        on_idle: Optional[Callable[[], None]] = None,
        # The sidecar passes its session-stale window; with no window an idle
        # FIFO never latches (only matters when ``on_idle`` is given).
        idle_secs: float = float("inf"),
    ) -> None:
        super().__init__()
        self._cfg = cfg
        # Pinged on every chunk of REAL audio (never on a silence tick) so the
        # session can tell a live, content-carrying stream from a stale idle one.
        self._on_audio = on_audio
        # Pinged once the FIFO has been SILENT (no writer / no content) for longer
        # than ``idle_secs`` — the session may have rotted (the Onkyo drops an idle
        # RAOP stream and pyatv's stream_file never errors). Latched here, during
        # the idle, so it's race-free against the next play's first audio chunk.
        self._on_idle = on_idle
        self._idle_secs = idle_secs
        self._last_real_monotonic = time.monotonic()
        self._header = _wav_header(cfg.sample_rate, cfg.channels)
        self._header_off = 0
        # Post-header read() calls — the session's establishment signal (the RTP
        # pump pulls these continuously once the receiver grants the stream; a
        # hung handshake never does). Counts silence ticks as well as real audio.
        self._pump_reads = 0
        # O_NONBLOCK: opening succeeds even before the pipe-sink attaches a writer
        # (we emit silence until it does), and reads never block.
        self._fd = os.open(cfg.fifo_path, os.O_RDONLY | os.O_NONBLOCK)

    def readable(self) -> bool:
        return True

    def seekable(self) -> bool:
        return False

    @property
    def pump_reads(self) -> int:
        return self._pump_reads

    def read(self, size: int = -1) -> bytes:
        n = self.CHUNK if size is None or size < 0 else size
        if self._header_off < len(self._header):
            chunk = self._header[self._header_off : self._header_off + n]
            self._header_off += len(chunk)
            return chunk
        self._pump_reads += 1
        # Wait briefly for live data; return whatever real audio is present AS-IS
        # (short reads are fine — pyatv will call again). NEVER pad real data with
        # silence: a partial FIFO chunk padded to `n` dilutes the content ~16:1
        # and drifts it away (UTM 2026-06-08, "no tone"). Only a genuine underrun
        # (no data at all) emits a bounded silence tick to keep AirPlay fed.
        ready, _, _ = select.select([self._fd], [], [], self.POLL_SECONDS)
        if ready:
            try:
                data = os.read(self._fd, n)  # b"" = no writer yet → fall through to silence
            except BlockingIOError:
                data = b""
            if data:
                self._last_real_monotonic = time.monotonic()
                if self._on_audio is not None:
                    self._on_audio()  # live content → refresh the session clock
                return data
        # Underrun (no real data): emit a bounded silence tick, and if the FIFO
        # has been silent past the window, latch the session stale so the next
        # start re-attaches a fresh stream rather than no-op'ing onto a dead one.
        if self._on_idle is not None and (time.monotonic() - self._last_real_monotonic) > self._idle_secs:
            self._on_idle()
        return b"\x00" * min(n, self.SILENCE_TICK)

    # Some miniaudio paths call read1(); alias it to read.
    read1 = read

    def close(self) -> None:
        try:
            os.close(self._fd)
        except Exception:  # noqa: BLE001
            pass
        finally:
            super().close()
