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
import signal
import time
from dataclasses import dataclass
from typing import Optional

# eISCP control and the live FIFO reader live in their own modules (10-A);
# re-exported here so AirplaySession looks eiscp_send/eiscp_query up in THIS
# namespace (tests patch them on this module) and existing callers keep working.
from eiscp import (  # noqa: F401 — re-exports
    _eiscp_packet,
    _parse_eiscp_payload,
    eiscp_power_on,
    eiscp_query,
    eiscp_reachable,
    eiscp_send,
    power_on_and_select_airplay,
)
from fifo_reader import _FifoWavReader, _wav_header  # noqa: F401 — re-exports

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
        await power_on_and_select_airplay(self._cfg, send=eiscp_send, remember=self._remember_input)

    async def _remember_input(self) -> None:
        saved = await eiscp_query(self._cfg, "SLIQSTN", "SLI")
        # saved is e.g. "SLI12"; keep just the 2-char code ("12") to restore later.
        if saved and len(saved) >= 5:
            self._saved_input = saved[3:]
            log.info("remembered Onkyo input %s; switching to AirPlay (%s)", self._saved_input, self._cfg.airplay_input)
        else:
            log.warning("could not read current Onkyo input; will not restore one on stop")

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
                    await power_on_and_select_airplay(self._cfg, send=eiscp_send)
                if not await self.ensure_connected():
                    failures += 1
                    continue
                reader = await asyncio.get_running_loop().run_in_executor(
                    None,
                    lambda: _FifoWavReader(
                        self._cfg,
                        on_audio=self._note_audio,
                        on_idle=self._mark_stale,
                        idle_secs=_SESSION_STALE_SECS,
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
