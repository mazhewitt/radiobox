"""eISCP (Integra Serial Control over Ethernet, TCP :60128) control of the Onkyo.

Moved verbatim out of ``airplay_sidecar`` (architecture-debt-survey 10-A). The
sidecar re-exports these names; its ``AirplaySession`` resolves ``eiscp_send`` /
``eiscp_query`` through its own module namespace so tests can patch them there.
"""
from __future__ import annotations

import asyncio
import logging
import struct
from typing import TYPE_CHECKING, Awaitable, Callable, Optional

if TYPE_CHECKING:  # pragma: no cover — type hints only (no import cycle)
    from airplay_sidecar import Config

log = logging.getLogger("radiobox-airplay")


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


async def power_on_and_select_airplay(
    cfg: Config,
    *,
    send: Optional[Callable[[Config, str], Awaitable[None]]] = None,
    remember: Optional[Callable[[], Awaitable[None]]] = None,
) -> None:
    """Wake the receiver and switch it to the AirPlay input, in the spec'd order:
    1) power ON (``PWR01``); 2) ``remember()`` — e.g. read & save the user's
    current input, which MUST happen before the switch so we save *their* input,
    not NET; 3) select the AirPlay input (``SLI<airplay_input>``).

    ``send`` defaults to :func:`eiscp_send`; callers pass their own module-level
    binding so it stays patchable where they look it up.
    """
    send = eiscp_send if send is None else send
    await send(cfg, "PWR01")
    if remember is not None:
        await remember()
    await send(cfg, f"SLI{cfg.airplay_input}")
