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
import ipaddress
import logging
import os
import struct
from dataclasses import dataclass
from typing import Optional

# pyatv and aiohttp are imported lazily (inside the methods/builders that use
# them) so the pure session/state logic is importable — and unit-testable —
# without the heavy native deps (pyatv pulls miniaudio's C wheel). `from
# __future__ import annotations` above already makes all type hints lazy strings.

log = logging.getLogger("radiobox-airplay")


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
        )


# ── eISCP wake ─────────────────────────────────────────────────────────────────

def _eiscp_packet(command: str) -> bytes:
    """Build an Integra Serial Control over Ethernet packet (TCP :60128).

    Validated in the feasibility gate: ``PWR01`` wakes the receiver from standby.
    """
    payload = f"!1{command}\r".encode("ascii")
    header = b"ISCP" + struct.pack(">II", 16, len(payload)) + bytes([0x01, 0x00, 0x00, 0x00])
    return header + payload


async def eiscp_power_on(cfg: Config) -> None:
    """Best-effort wake. AirPlay auto-selects the input once the unit is on."""
    try:
        reader, writer = await asyncio.wait_for(
            asyncio.open_connection(cfg.onkyo_host, cfg.eiscp_port), timeout=3
        )
        writer.write(_eiscp_packet("PWR01"))
        await writer.drain()
        writer.close()
        await writer.wait_closed()
        log.info("eISCP PWR01 sent to %s:%d", cfg.onkyo_host, cfg.eiscp_port)
        del reader
    except Exception as exc:  # noqa: BLE001 — wake is best-effort
        log.warning("eISCP wake failed (%s); relying on receiver already on", exc)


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


class _FifoWavReader:
    """A blocking file-like presenting [WAV header || FIFO bytes] to pyatv.

    Construction is run in a thread executor (the ``open()`` blocks until a
    writer appears). ``read()`` itself is a blocking FIFO read; pyatv's
    miniaudio backend drives it — the exact threading model (whether pyatv calls
    ``read`` on the loop or in its own thread) is confirmed on the Pi by gate
    1.6 along with the header/quantum tuning. ``read`` returns b"" only on a real
    EOF (writer closed) so pyatv ends the stream and the loop reconnects.
    """

    def __init__(self, cfg: Config) -> None:
        self._cfg = cfg
        self._header = _wav_header(cfg.sample_rate, cfg.channels)
        self._header_off = 0
        self._fifo = open(cfg.fifo_path, "rb")  # blocks until a writer appears

    def read(self, n: int = -1) -> bytes:
        if self._header_off < len(self._header):
            chunk = self._header[self._header_off : None if n < 0 else self._header_off + n]
            self._header_off += len(chunk)
            return chunk
        return self._fifo.read(n)

    def close(self) -> None:
        try:
            self._fifo.close()
        except Exception:  # noqa: BLE001
            pass


# ── Session manager ────────────────────────────────────────────────────────────

class AirplaySession:
    """Owns the pyatv connection, the streaming loop, and volume access."""

    def __init__(self, cfg: Config) -> None:
        self._cfg = cfg
        self._atv = None  # pyatv interface
        self._lock = asyncio.Lock()
        self._stream_task: Optional[asyncio.Task] = None
        # Cached state maintained by the streaming loop so the HTTP `/status`
        # probe (the resolver's reachability + volume read) NEVER blocks behind
        # the connect lock. Without this, a `/status` mid-reconnect waited out the
        # full 5 s mDNS scan that ensure_connected holds `_lock` for — which both
        # tripped the container healthcheck and stalled the resolver. The loop
        # owns the truth; `/status` reads these instantly.
        self._connected = False
        self._last_volume: Optional[int] = None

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
        # Cached, lock-free: reflects the streaming loop's live connection state
        # so `/status` answers instantly even while a reconnect scan holds `_lock`.
        return self._connected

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

    # -- streaming loop --------------------------------------------------------

    async def _wake(self) -> None:
        """Best-effort eISCP PWR01 so the Onkyo is out of standby BEFORE we scan.

        AirPlay isn't advertised while the receiver sleeps, so scanning a standby
        Onkyo finds nothing. Pre-fix the power-on came AFTER a successful connect,
        so a sleeping Onkyo was a deadlock (never discovered → never woken). PWR01
        is idempotent (power ON, not toggle), so re-sending while it boots is safe.
        """
        try:
            await eiscp_power_on(self._cfg)
        except Exception as exc:  # noqa: BLE001 — wake is best-effort
            log.debug("eISCP wake failed (will still attempt connect): %s", exc)

    async def run_streaming(self) -> None:
        """Reconnecting loop: wake, discover/connect, (re)open the FIFO, stream."""
        while True:
            try:
                await self._wake()  # wake BEFORE scan — a standby Onkyo isn't discoverable
                if not await self.ensure_connected():
                    await asyncio.sleep(2)  # boot/backoff before re-waking + re-scanning
                    continue
                reader = await asyncio.get_running_loop().run_in_executor(
                    None, _FifoWavReader, self._cfg
                )
                log.info("streaming FIFO %s → Onkyo", self._cfg.fifo_path)
                try:
                    await self._atv.stream.stream_file(reader)
                finally:
                    reader.close()
                log.info("stream ended (writer closed); reopening FIFO")
            except Exception as exc:  # noqa: BLE001 — never let the loop die
                log.warning("streaming error: %s; reconnecting", exc)
                await self._close_atv()
                await asyncio.sleep(2)


# ── HTTP contract ──────────────────────────────────────────────────────────────

def build_app(session: AirplaySession):
    from aiohttp import web  # lazy: see the import note at module top

    app = web.Application()

    async def status(_req: web.Request) -> web.Response:
        reachable = await session.reachable()
        vol = await session.volume_percent() if reachable else None
        return web.json_response({"reachable": reachable, "volume_percent": vol})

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

    app.add_routes([web.get("/status", status), web.post("/volume", volume)])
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

    await session.run_streaming()  # runs forever


def main() -> None:
    asyncio.run(amain())


if __name__ == "__main__":
    main()
