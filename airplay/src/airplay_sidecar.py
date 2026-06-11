"""radiobox-airplay — the living-room AirPlay-2 sender (pipewire-airplay-zones §2.8).

The Onkyo TX-NR6100 is AirPlay-2-only: PipeWire's legacy ``module-raop-sink`` is
refused with a 403 (feasibility gate 2026-06-07, see
``openspec/changes/pipewire-airplay-zones/feasibility/OUTCOMES.md``). pyatv does
the AirPlay-2 HAP handshake and works — confirmed by ear on the Pi (arm64).

So the living-room path is a *separate sender* rather than a PipeWire sink:

    PipeWire pipe-sink  →  FIFO (raw PCM)  →  this sidecar  →  Onkyo (AirPlay-2)

This process:

  * discovers the Onkyo via mDNS (pyatv scan; only works on the shared subnet —
    Pi ✓, UTM ✗) and keeps an AirPlay session,
  * wakes the receiver from standby over eISCP (``PWR01`` to ``:60128``) before
    streaming — AirPlay then auto-selects the input,
  * streams the FIFO to the Onkyo live,
  * exposes a tiny HTTP contract the resolver uses for reachability + volume:

        GET  /status            → {"reachable": bool, "volume_percent": int|null}
        POST /volume {"percent"} → {"volume_percent": int}

The resolver enforces the *safe volume cap* (the Onkyo is a high-power amp); this
sidecar also clamps to ``AIRPLAY_VOLUME_CAP`` as belt-and-braces so a bug or a
direct call can never drive the room to 100%.

NOTE (gate 1.6): the exact FIFO→pyatv live-attach (header/quantum/reconnect) is
confirmed on the Pi before this ships. The streaming loop below is the validated
structure; ``_open_pcm_stream`` carries the header detail that gate 1.6 pins.
"""
from __future__ import annotations

import asyncio
import io
import ipaddress
import logging
import os
import select
import signal
import struct
import time
from dataclasses import dataclass
from typing import Callable, Optional

# pyatv and aiohttp are imported lazily (inside the methods/builders that use
# them) so the pure session/state logic is importable — and unit-testable —
# without the heavy native deps (pyatv pulls miniaudio's C wheel). `from
# __future__ import annotations` above already makes all type hints lazy strings.

log = logging.getLogger("radiobox-airplay")

# A session that's been *active* but has carried no real audio (only underrun
# silence) for longer than this is treated as STALE on the next start: the Onkyo
# may have dropped the idle RAOP stream (which pyatv's stream_file never surfaces
# as an error), so a no-op start would pour fresh audio into a dead stream and
# the room stays silent (UTM 2026-06-09, the "session wedge"). Past the window we
# re-attach a fresh stream. Wider than any normal first-byte buffering gap so a
# healthy station change (audio flowing) is still a seamless no-op.
_SESSION_STALE_SECS = float(os.environ.get("RADIOBOX_AIRPLAY_STALE_SECS", "30"))

# Establishment gate for each stream attach attempt (task 4.11). pyatv's RTP
# pump pulls the reader continuously (~20 reads/s) once the receiver grants the
# audio session; a wedged receiver (it SYN-drops its own advertised event port
# after rapid session cycling — observed live on UTM 2026-06-10/11) leaves the
# handshake hanging on a TCP connect the kernel only abandons after ~134 s. If
# the pump hasn't pulled _ESTABLISH_READS post-header reads within
# _ESTABLISH_TIMEOUT_SECS, the attempt is cancelled and retried with backoff.
# The reads threshold sits far above the decoder-init probe (a couple of reads)
# and far below one second of healthy pumping, and counts silence ticks too —
# an established-but-idle stream still pumps.
_ESTABLISH_TIMEOUT_SECS = float(os.environ.get("RADIOBOX_AIRPLAY_ESTABLISH_SECS", "20"))
_ESTABLISH_READS = 50

# End-of-session input restore (task 4.8): `SLI<restore>` immediately followed
# by `PWR00` raced on the receiver — the power-off landed before the input
# change applied, so the next manual power-on woke up on AirPlay instead of the
# user's input. The stop path polls `SLIQSTN` until the restored input reads
# back, bounded by _RESTORE_CONFIRM_SECS, before powering off.
_RESTORE_CONFIRM_SECS = float(os.environ.get("RADIOBOX_AIRPLAY_RESTORE_CONFIRM_SECS", "3"))
_RESTORE_POLL_SECS = 0.2


def _retry_delay(failures: int) -> float:
    """Backoff before the next re-attach attempt: 2, 4, 8, 16, 32, capped 60 s.
    The Onkyo's post-wedge lockout clears in ~2–5 min on its own; short early
    retries catch transients, the cap keeps polling it without hammering."""
    return float(min(60, 2 * (2 ** max(0, failures - 1))))


# ── Config ────────────────────────────────────────────────────────────────────

@dataclass(frozen=True)
class Config:
    onkyo_host: str            # mDNS/IP of the Onkyo (for scan filtering + eISCP)
    fifo_path: str             # the PipeWire pipe-sink FIFO (raw PCM)
    eiscp_port: int
    http_host: str
    http_port: int
    sample_rate: int           # must match the pipe-sink (44100)
    channels: int
    volume_cap: int            # hard ceiling (defense-in-depth; resolver also caps)
    scan_timeout: float
    airplay_input: str         # eISCP SLI code to select for AirPlay (NET = "2B")

    @staticmethod
    def from_env() -> "Config":
        onkyo_host = os.environ.get("RADIOBOX_ONKYO_HOST", "192.168.2.183")
        # pyatv's unicast scanner does IPv4Address(host); a hostname raises deep
        # in scan() and surfaces as a misleading "not found". Fail loud here.
        try:
            ipaddress.IPv4Address(onkyo_host)
        except ipaddress.AddressValueError as exc:
            raise SystemExit(
                f"RADIOBOX_ONKYO_HOST must be a dotted IPv4 address, got {onkyo_host!r}"
            ) from exc
        return Config(
            onkyo_host=onkyo_host,
            fifo_path=os.environ.get("RADIOBOX_AIRPLAY_FIFO", "/run/radiobox/living-room.pcm"),
            eiscp_port=int(os.environ.get("RADIOBOX_ONKYO_EISCP_PORT", "60128")),
            http_host=os.environ.get("RADIOBOX_AIRPLAY_HTTP_HOST", "127.0.0.1"),
            http_port=int(os.environ.get("RADIOBOX_AIRPLAY_HTTP_PORT", "8730")),
            sample_rate=int(os.environ.get("RADIOBOX_AIRPLAY_RATE", "44100")),
            channels=int(os.environ.get("RADIOBOX_AIRPLAY_CHANNELS", "2")),
            volume_cap=int(os.environ.get("RADIOBOX_LIVING_ROOM_VOLUME_CAP", "50")),
            scan_timeout=float(os.environ.get("RADIOBOX_AIRPLAY_SCAN_TIMEOUT", "5")),
            # Onkyo input selector for AirPlay. AirPlay lives under the NETWORK
            # input on the TX-NR6100; eISCP SLI code for NET is "2B".
            airplay_input=os.environ.get("RADIOBOX_ONKYO_AIRPLAY_INPUT", "2B"),
        )


# ── eISCP wake ─────────────────────────────────────────────────────────────────

def _eiscp_packet(command: str) -> bytes:
    """Build an Integra Serial Control over Ethernet packet (TCP :60128).

    Validated in the feasibility gate: ``PWR01`` wakes the receiver from standby.
    """
    payload = f"!1{command}\r".encode("ascii")
    header = b"ISCP" + struct.pack(">II", 16, len(payload)) + bytes([0x01, 0x00, 0x00, 0x00])
    return header + payload


def _parse_eiscp_payload(data: bytes) -> Optional[str]:
    """Extract the command body from an ISCP response frame.

    Frame: b"ISCP" + >II(header_size, data_size) + version/reserved + payload.
    Payload is b"!1<CMD>\\x1a\\r\\n" — strip the "!1" unit prefix and the EOF/CR/LF
    trailer, returning e.g. "SLI12" or "PWR01".
    """
    if len(data) < 16 or data[:4] != b"ISCP":
        return None
    _hs, data_size = struct.unpack(">II", data[4:12])
    payload = data[16:16 + data_size]
    text = payload.split(b"\x1a", 1)[0].rstrip(b"\r\n").decode("ascii", "ignore")
    return text[2:] if text.startswith("!1") else text


async def eiscp_send(cfg: Config, command: str) -> None:
    """Fire-and-forget an eISCP command (e.g. PWR01/PWR00/SLI2B). Best-effort."""
    try:
        _reader, writer = await asyncio.wait_for(
            asyncio.open_connection(cfg.onkyo_host, cfg.eiscp_port), timeout=3
        )
        writer.write(_eiscp_packet(command))
        await writer.drain()
        writer.close()
        await writer.wait_closed()
        log.info("eISCP %s sent to %s:%d", command, cfg.onkyo_host, cfg.eiscp_port)
    except Exception as exc:  # noqa: BLE001 — control is best-effort
        log.warning("eISCP %s failed: %s", command, exc)


async def eiscp_query(cfg: Config, command: str, expect_prefix: str, timeout: float = 3.0) -> Optional[str]:
    """Send a query (e.g. SLIQSTN) and return the payload of the first response
    whose body starts with ``expect_prefix`` (e.g. "SLI" → "SLI12"). None on
    timeout/error. The Onkyo emits unsolicited frames, so we read until ours.
    """
    writer = None
    try:
        reader, writer = await asyncio.wait_for(
            asyncio.open_connection(cfg.onkyo_host, cfg.eiscp_port), timeout=3
        )
        writer.write(_eiscp_packet(command))
        await writer.drain()
        loop = asyncio.get_running_loop()
        deadline = loop.time() + timeout
        while loop.time() < deadline:
            header = await asyncio.wait_for(reader.readexactly(16), timeout=max(0.1, deadline - loop.time()))
            if header[:4] != b"ISCP":
                continue
            _hs, data_size = struct.unpack(">II", header[4:12])
            body = await asyncio.wait_for(reader.readexactly(data_size), timeout=max(0.1, deadline - loop.time()))
            text = _parse_eiscp_payload(header + body)
            if text and text.startswith(expect_prefix):
                return text
        return None
    except Exception as exc:  # noqa: BLE001 — query is best-effort
        log.warning("eISCP query %s failed: %s", command, exc)
        return None
    finally:
        if writer is not None:
            writer.close()
            try:
                await writer.wait_closed()
            except Exception:  # noqa: BLE001
                pass


async def eiscp_reachable(cfg: Config, timeout: float = 2.0) -> bool:
    """Passive reachability: can we open the eISCP port? Works in network standby
    and does NOT change power/input (no command is sent), so the resolver can
    probe living-room reachability without waking the receiver."""
    writer = None
    try:
        _reader, writer = await asyncio.wait_for(
            asyncio.open_connection(cfg.onkyo_host, cfg.eiscp_port), timeout=timeout
        )
        return True
    except Exception:  # noqa: BLE001
        return False
    finally:
        if writer is not None:
            writer.close()
            try:
                await writer.wait_closed()
            except Exception:  # noqa: BLE001
                pass


async def eiscp_power_on(cfg: Config) -> None:
    """Compat wrapper — wake via PWR01."""
    await eiscp_send(cfg, "PWR01")


# ── PCM → WAV streaming wrapper ────────────────────────────────────────────────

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
        idle_secs: float = _SESSION_STALE_SECS,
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


# ── Session manager ────────────────────────────────────────────────────────────

class AirplaySession:
    """Owns the pyatv connection, the streaming loop, and volume access."""

    def __init__(self, cfg: Config) -> None:
        self._cfg = cfg
        self._atv = None  # pyatv interface
        self._lock = asyncio.Lock()
        # Cached state maintained by the streaming loop so the HTTP `/status`
        # probe (the resolver's reachability + volume read) NEVER blocks behind
        # the connect lock. Without this, a `/status` mid-reconnect waited out the
        # full 5 s mDNS scan that ensure_connected holds `_lock` for — which both
        # tripped the container healthcheck and stalled the resolver. The loop
        # owns the truth; `/status` reads these instantly.
        self._connected = False
        self._last_volume: Optional[int] = None
        # Session lifecycle: streaming is command-driven (POST /session), NOT
        # eager — the sidecar must not commandeer the Onkyo until content is
        # actually routed to living_room. `_saved_input` is the SLI code the
        # receiver was on before we switched it to AirPlay, restored on stop.
        self._session_lock = asyncio.Lock()
        self._session_active = False
        self._saved_input: Optional[str] = None
        self._stream_task: Optional[asyncio.Task] = None
        # Liveness clock for stale-session detection. `_session_started` is set
        # when a session begins (or a stream restarts); `_last_audio` is bumped by
        # the FIFO reader on every real-audio chunk. A session that's gone past
        # `_SESSION_STALE_SECS` with no real audio is re-attached on next start.
        self._session_started_monotonic: Optional[float] = None
        self._last_audio_monotonic: Optional[float] = None
        # Set by the reader (race-free, during the idle) once the FIFO has been
        # silent past the staleness window; cleared only by a (re)attach.
        self._stale_latched = False
        # True once the CURRENT stream attempt has been granted by the receiver
        # (its RTP pump is pulling the reader); False between/during attaches.
        self._established = False

    # -- reachability + connection --------------------------------------------

    async def _connect(self) -> None:
        """Scan for the Onkyo and connect. mDNS is subnet-local (Pi only).

        NOTE: ``RADIOBOX_ONKYO_HOST`` MUST be a dotted IPv4 — pyatv's unicast
        scanner constructs ``IPv4Address(host)`` from it and raises on a
        hostname. ``Config.from_env`` validates this so the failure is loud, not
        a misleading "not found".
        """
        import pyatv  # lazy: keeps the module importable without the native dep

        await self._close_atv()  # drop any stale half-open connection first
        loop = asyncio.get_running_loop()
        # MULTICAST scan + filter by IP — NOT a unicast scan(hosts=[ip]). The
        # Onkyo answers only multicast mDNS, so the unicast scan returns nothing
        # even on-subnet (confirmed on UTM 2026-06-08: unicast → [], multicast →
        # found at 192.168.2.183). We scan the link and pick our receiver by
        # address (onkyo_host is validated as a dotted IPv4 in Config.from_env).
        want = ipaddress.IPv4Address(self._cfg.onkyo_host)
        results = await pyatv.scan(loop, timeout=self._cfg.scan_timeout)
        match = next((r for r in results if ipaddress.IPv4Address(str(r.address)) == want), None)
        if match is None:
            raise RuntimeError(f"Onkyo not found via mDNS at {self._cfg.onkyo_host}")
        self._atv = await pyatv.connect(match, loop)
        self._connected = True
        # Prime the cached volume so `/status` can report it before the first
        # explicit set; best-effort (a momentary read miss leaves the prior value).
        try:
            self._last_volume = int(round(self._atv.audio.volume))
        except Exception as exc:  # noqa: BLE001
            log.debug("initial volume read failed: %s", exc)
        log.info("connected to Onkyo at %s", self._cfg.onkyo_host)

    async def _close_atv(self) -> None:
        """Close and drop the pyatv connection so we never leak sessions/fds."""
        atv = self._atv
        self._atv = None
        self._connected = False
        if atv is not None:
            try:
                atv.close()
            except Exception as exc:  # noqa: BLE001
                log.debug("atv.close() failed: %s", exc)

    async def ensure_connected(self) -> bool:
        async with self._lock:
            if self._atv is not None:
                return True
            try:
                await self._connect()
                return True
            except Exception as exc:  # noqa: BLE001
                log.warning("connect failed: %s", exc)
                await self._close_atv()
                return False

    async def reachable(self) -> bool:
        # During an active session, the live AirPlay connection is the truth
        # (lock-free short-circuit). Otherwise probe eISCP passively — it answers
        # in network standby and does NOT wake the receiver, so the resolver can
        # check living-room reachability before switching without powering it on.
        if self._connected:
            return True
        return await eiscp_reachable(self._cfg)

    async def volume_percent(self) -> Optional[int]:
        # Cached, lock-free (see reachable). Primed at connect, refreshed on each
        # set_volume; None until the first successful connect.
        return self._last_volume

    async def set_volume(self, percent: int) -> int:
        if not await self.ensure_connected():
            raise RuntimeError("Onkyo unreachable")
        target = max(0, min(self._cfg.volume_cap, int(percent)))  # hard cap
        await self._atv.audio.set_volume(float(target))
        # Read back the device volume; the AirPlay backend updates it via a push
        # notification, so a momentary miss falls back to the (capped) target we
        # just set rather than lying about a different value.
        try:
            observed = int(round(self._atv.audio.volume))
        except Exception as exc:  # noqa: BLE001 — set succeeded; report the target
            log.warning("volume read-back unavailable (%s); reporting target %d", exc, target)
            observed = target
        self._last_volume = observed  # keep the /status cache fresh
        return observed

    # -- session lifecycle -----------------------------------------------------

    async def _begin_onkyo(self) -> None:
        """Start-of-stream receiver prep (the requested lifecycle, in order):
        1) power ON (PWR01); 2) read & remember the current input (SLIQSTN); 3)
        switch to the AirPlay/NET input (SLI<airplay_input>). Step 2 must precede
        any AirPlay activity so we save the *user's* input, not NET."""
        await eiscp_send(self._cfg, "PWR01")
        saved = await eiscp_query(self._cfg, "SLIQSTN", "SLI")
        # saved is e.g. "SLI12"; keep just the 2-char code ("12") to restore later.
        if saved and len(saved) >= 5:
            self._saved_input = saved[3:]
            log.info("remembered Onkyo input %s; switching to AirPlay (%s)", self._saved_input, self._cfg.airplay_input)
        else:
            log.warning("could not read current Onkyo input; will not restore one on stop")
        await eiscp_send(self._cfg, f"SLI{self._cfg.airplay_input}")

    async def _end_onkyo(self) -> None:
        """End-of-stream restore: put the receiver back on the remembered input,
        confirm it applied, then power it OFF (PWR00). The confirmation poll is
        bounded (task 4.8): an unconfirmed restore still powers off so a mute or
        flaky receiver never leaves the room blaring."""
        if self._saved_input:
            restored = f"SLI{self._saved_input}"
            await eiscp_send(self._cfg, restored)
            deadline = time.monotonic() + _RESTORE_CONFIRM_SECS
            while True:
                current = await eiscp_query(self._cfg, "SLIQSTN", "SLI", timeout=1.0)
                if current == restored:
                    log.info("restored Onkyo input %s (confirmed)", self._saved_input)
                    break
                if time.monotonic() >= deadline:
                    log.warning(
                        "input restore to %s unconfirmed after %.1fs (read %s); powering off anyway",
                        self._saved_input, _RESTORE_CONFIRM_SECS, current,
                    )
                    break
                await asyncio.sleep(_RESTORE_POLL_SECS)
            self._saved_input = None
        await eiscp_send(self._cfg, "PWR00")

    def _note_audio(self) -> None:
        """Reader callback: real audio is flowing, so the stream is live. Does NOT
        clear the stale latch — once the reader has seen the session go idle, only
        a re-attach is trusted (audio can flow into a silently-dead RAOP stream)."""
        self._last_audio_monotonic = time.monotonic()

    def _mark_stale(self) -> None:
        """Reader callback: the FIFO has been idle past the window — latch stale."""
        self._stale_latched = True

    def _is_stale(self) -> bool:
        """True if this active session is known stale: the reader latched a long
        idle, OR (belt-and-braces, for a stream_file that stopped reading) it has
        carried no real audio since it started, past the window."""
        if self._stale_latched:
            return True
        reference = self._last_audio_monotonic or self._session_started_monotonic
        if reference is None:
            return False
        return (time.monotonic() - reference) > _SESSION_STALE_SECS

    async def _restart_stream(self) -> None:
        """Heal a stale session: tear down the (possibly dead) stream task and
        pyatv connection, then spin up a fresh stream — WITHOUT power-cycling the
        receiver (it stays on; only the AirPlay attach is renewed). Caller holds
        ``_session_lock``; the stream loop never takes it, so cancel-await is safe.
        """
        task = self._stream_task
        self._stream_task = None
        if task is not None:
            task.cancel()
            try:
                await task
            except asyncio.CancelledError:
                pass
        await self._close_atv()
        self._last_audio_monotonic = None
        self._session_started_monotonic = time.monotonic()
        self._stale_latched = False
        self._established = False
        self._stream_task = asyncio.create_task(self._stream_loop())
        log.info("stale session re-attached (fresh AirPlay stream)")

    async def start_session(self) -> None:
        """Begin streaming living_room → Onkyo. Powers on + switches input, then
        runs the FIFO pump (with reconnect) until stop_session. Idempotent for a
        HEALTHY active session; an active-but-STALE one is re-attached so new
        content never lands on a silently-dead stream (the session wedge)."""
        async with self._session_lock:
            if self._session_active:
                if self._is_stale():
                    log.warning(
                        "session active but stale (no audio for >%.0fs) — re-attaching",
                        _SESSION_STALE_SECS,
                    )
                    await self._restart_stream()
                return
            self._session_active = True
            self._session_started_monotonic = time.monotonic()
            self._last_audio_monotonic = None
            self._stale_latched = False
            await self._begin_onkyo()
            self._stream_task = asyncio.create_task(self._stream_loop())
            log.info("session started")

    async def stop_session(self) -> None:
        """Stop streaming and restore the receiver (idempotent)."""
        async with self._session_lock:
            if not self._session_active:
                return
            self._session_active = False
            self._established = False
            task = self._stream_task
            self._stream_task = None
        if task is not None:
            task.cancel()
            try:
                await task
            except asyncio.CancelledError:
                pass
        await self._close_atv()
        await self._end_onkyo()
        log.info("session stopped")

    @property
    def streaming(self) -> bool:
        return self._session_active

    @property
    def established(self) -> bool:
        return self._established

    async def _stream_loop(self) -> None:
        """FIFO → Onkyo pump for the duration of a session.

        Each attach attempt is gated on ESTABLISHMENT — the receiver's RTP pump
        pulling the reader — so a wedged receiver (SYN-dropped event port, task
        4.11) costs ``_ESTABLISH_TIMEOUT_SECS``, not the kernel's ~134 s connect
        hang. Failed attempts retry with exponential backoff, re-driving PWR01 +
        the AirPlay input first: the receiver drops to standby
        (keepAliveLowPower) while an attempt hangs, and a retry that skips the
        wake hammers a sleeping receiver forever (the 2026-06-10 death spiral).
        Exits when the session is stopped (task cancelled).
        """
        failures = 0
        while self._session_active:
            try:
                if failures:
                    delay = _retry_delay(failures)
                    log.warning(
                        "re-attach attempt %d in %.0fs (re-driving receiver wake first)",
                        failures + 1, delay,
                    )
                    await asyncio.sleep(delay)
                    await eiscp_send(self._cfg, "PWR01")
                    await eiscp_send(self._cfg, f"SLI{self._cfg.airplay_input}")
                if not await self.ensure_connected():
                    failures += 1
                    continue
                reader = await asyncio.get_running_loop().run_in_executor(
                    None,
                    lambda: _FifoWavReader(
                        self._cfg, on_audio=self._note_audio, on_idle=self._mark_stale
                    ),
                )
                log.info("streaming FIFO %s → Onkyo", self._cfg.fifo_path)
                stream = asyncio.create_task(self._atv.stream.stream_file(reader))
                try:
                    deadline = time.monotonic() + _ESTABLISH_TIMEOUT_SECS
                    while not stream.done() and reader.pump_reads < _ESTABLISH_READS:
                        if time.monotonic() > deadline:
                            raise RuntimeError(
                                f"audio session not established within "
                                f"{_ESTABLISH_TIMEOUT_SECS:.0f}s (receiver lockout?)"
                            )
                        await asyncio.sleep(0.25)
                    if not stream.done():
                        self._established = True
                        failures = 0
                        log.info("AirPlay audio session established")
                    await stream
                finally:
                    if not stream.done():
                        stream.cancel()
                        try:
                            await stream
                        except (asyncio.CancelledError, Exception):  # noqa: BLE001
                            pass
                    self._established = False
                    reader.close()
                log.info("stream ended (writer closed); reopening FIFO")
            except asyncio.CancelledError:
                raise
            except Exception as exc:  # noqa: BLE001 — keep the session alive
                failures += 1
                log.warning("streaming error: %s (attempt %d failed)", exc, failures)
                await self._close_atv()


# ── HTTP contract ──────────────────────────────────────────────────────────────

def build_app(session: AirplaySession):
    from aiohttp import web  # lazy: see the import note at module top

    app = web.Application()

    async def status(_req: web.Request) -> web.Response:
        reachable = await session.reachable()
        vol = await session.volume_percent() if reachable else None
        return web.json_response(
            {
                "reachable": reachable,
                "volume_percent": vol,
                "streaming": session.streaming,
                # True only once the receiver's RTP pump is actually pulling the
                # current stream — `streaming` alone just means a session was
                # requested (it stays true through the whole retry/backoff grind).
                "established": session.established,
            }
        )

    async def volume(req: web.Request) -> web.Response:
        try:
            body = await req.json()
            percent = int(body["percent"])
        except Exception:  # noqa: BLE001
            return web.json_response({"error": "expected {\"percent\": int}"}, status=400)
        try:
            observed = await session.set_volume(percent)
        except Exception as exc:  # noqa: BLE001
            return web.json_response({"error": str(exc)}, status=503)
        return web.json_response({"volume_percent": observed})

    async def session_ctl(req: web.Request) -> web.Response:
        """Start/stop the living_room stream session. The resolver calls this
        when it routes content to / away from living_room (start = power on +
        save input + switch to AirPlay + stream; stop = restore input + power off).
        """
        try:
            body = await req.json()
            action = str(body["action"]).lower()
        except Exception:  # noqa: BLE001
            return web.json_response({"error": "expected {\"action\": \"start\"|\"stop\"}"}, status=400)
        if action == "start":
            await session.start_session()
        elif action == "stop":
            await session.stop_session()
        else:
            return web.json_response({"error": f"unknown action {action!r}"}, status=400)
        return web.json_response({"streaming": session.streaming})

    app.add_routes([
        web.get("/status", status),
        web.post("/volume", volume),
        web.post("/session", session_ctl),
    ])
    return app


async def amain() -> None:
    from aiohttp import web  # lazy: see the import note at module top

    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s %(name)s: %(message)s")
    cfg = Config.from_env()
    session = AirplaySession(cfg)

    app = build_app(session)
    runner = web.AppRunner(app)
    await runner.setup()
    site = web.TCPSite(runner, cfg.http_host, cfg.http_port)
    await site.start()
    log.info("HTTP contract on http://%s:%d", cfg.http_host, cfg.http_port)

    # Streaming is command-driven (POST /session). The sidecar stays IDLE — it
    # does NOT wake or grab the Onkyo — until the resolver starts a session, so
    # nothing plays in the living room until content is routed there. Idle here
    # until shutdown; on SIGTERM (podman stop) restore the receiver if a session
    # was active (put its input back + power off).
    stop = asyncio.Event()
    loop = asyncio.get_running_loop()
    for sig in (signal.SIGTERM, signal.SIGINT):
        try:
            loop.add_signal_handler(sig, stop.set)
        except (NotImplementedError, RuntimeError):
            pass  # signal handlers unavailable (e.g. non-main thread)
    try:
        await stop.wait()
    finally:
        await session.stop_session()  # idempotent: restores input + powers off if active
        await runner.cleanup()


def main() -> None:
    asyncio.run(amain())


if __name__ == "__main__":
    main()
