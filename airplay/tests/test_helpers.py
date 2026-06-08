"""Pure-helper tests for the airplay sidecar (eISCP framing + streaming WAV header).

The live AirPlay path needs pyatv + the real Onkyo (Pi-only, gate 1.6); these
tests lock down the deterministic byte-level helpers that the gate validated.
Skips cleanly where the sidecar's deps (pyatv/aiohttp) aren't installed.
"""
import asyncio
import struct

import pytest

sc = pytest.importorskip("airplay_sidecar")


def _cfg():
    return sc.Config(
        onkyo_host="192.168.2.183",
        fifo_path="/tmp/living-room.pcm",
        eiscp_port=60128,
        http_host="127.0.0.1",
        http_port=8730,
        sample_rate=44100,
        channels=2,
        volume_cap=50,
        scan_timeout=5.0,
    )


def test_status_reads_are_lock_free_while_a_reconnect_holds_the_lock():
    """Regression: `/status` (reachable + volume) must NOT block on the connect
    lock. The streaming loop holds `_lock` for the whole multi-second mDNS scan
    on every reconnect; a `/status` that awaited the same lock stalled out the
    container healthcheck and the resolver's reachability probe (UTM 2026-06-08).
    """
    session = sc.AirplaySession(_cfg())

    async def scenario():
        async with session._lock:  # simulate an in-flight reconnect scan
            session._connected = True
            session._last_volume = 42
            # If these awaited `_lock`, wait_for would TimeoutError here.
            reachable = await asyncio.wait_for(session.reachable(), timeout=0.5)
            vol = await asyncio.wait_for(session.volume_percent(), timeout=0.5)
        return reachable, vol

    reachable, vol = asyncio.run(scenario())
    assert reachable is True
    assert vol == 42


def test_streaming_loop_wakes_before_it_scans():
    """Regression: a standby Onkyo isn't discoverable over AirPlay, so the loop
    MUST eISCP-wake BEFORE ensure_connected (the scan). Pre-fix the power-on came
    after a successful connect → a sleeping Onkyo was never woken (deadlock).
    """
    session = sc.AirplaySession(_cfg())
    calls = []

    async def fake_wake():
        calls.append("wake")

    async def fake_ensure():
        calls.append("scan")
        return False  # never connects → loop falls through to its backoff sleep

    session._wake = fake_wake
    session.ensure_connected = fake_ensure

    async def scenario():
        task = asyncio.create_task(session.run_streaming())
        await asyncio.sleep(0.05)  # let the first iteration run, then stop the loop
        task.cancel()
        try:
            await task
        except asyncio.CancelledError:
            pass

    asyncio.run(scenario())
    assert calls[:2] == ["wake", "scan"]


def test_fresh_session_is_unreachable_with_no_cached_volume():
    session = sc.AirplaySession(_cfg())

    async def scenario():
        return await session.reachable(), await session.volume_percent()

    reachable, vol = asyncio.run(scenario())
    assert reachable is False
    assert vol is None


def test_eiscp_packet_pwr01_matches_validated_framing():
    pkt = sc._eiscp_packet("PWR01")
    # ISCP magic, 16-byte header, then the "!1PWR01\r" payload.
    assert pkt[:4] == b"ISCP"
    header_size, data_size = struct.unpack(">II", pkt[4:12])
    assert header_size == 16
    payload = b"!1PWR01\r"
    assert data_size == len(payload)
    assert pkt[12] == 0x01  # version
    assert pkt[16:] == payload


def test_wav_header_is_streaming_sized_and_well_formed():
    hdr = sc._wav_header(44100, 2, 16)
    assert hdr[:4] == b"RIFF"
    assert hdr[8:12] == b"WAVE"
    # Large-but-valid data size so miniaudio keeps reading the FIFO (gate finding:
    # 0xFFFFFFFF returns instantly; 0x7FFFFFFF streams).
    (data_size,) = struct.unpack("<I", hdr[-4:])
    assert data_size == 0x7FFFFFFF
    # fmt chunk: PCM(1), 2ch, 44100, 16-bit. The 20-byte fmt subchunk body spans
    # bytes 16:36 (subchunk-size, format, channels, rate, byte-rate, align, bits);
    # byte 36 onward is the "data" tag, not part of the fmt fields.
    fmt = struct.unpack("<IHHIIHH", hdr[16:36])
    assert fmt[1] == 1 and fmt[2] == 2 and fmt[3] == 44100 and fmt[6] == 16
