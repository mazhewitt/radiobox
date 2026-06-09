"""Pure-helper tests for the airplay sidecar (eISCP framing + streaming WAV header).

The live AirPlay path needs pyatv + the real Onkyo (Pi-only, gate 1.6); these
tests lock down the deterministic byte-level helpers that the gate validated.
Skips cleanly where the sidecar's deps (pyatv/aiohttp) aren't installed.
"""
import asyncio
import dataclasses
import io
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
        airplay_input="2B",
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


def test_session_start_saves_input_switches_to_airplay_then_stop_restores_and_powers_off(monkeypatch):
    """The requested receiver lifecycle, in exact order. START: power on (PWR01),
    read+remember the current input (SLIQSTN→SLI12), switch to AirPlay (SLI2B).
    STOP: restore the saved input (SLI12), power off (PWR00).
    """
    session = sc.AirplaySession(_cfg())
    calls = []

    async def fake_send(cfg, cmd):
        calls.append(("send", cmd))

    async def fake_query(cfg, cmd, expect, timeout=3.0):
        calls.append(("query", cmd))
        return "SLI12"  # receiver currently on the TV input

    async def fake_stream_loop():
        try:
            await asyncio.Event().wait()  # idle until the session is stopped (cancelled)
        except asyncio.CancelledError:
            raise

    monkeypatch.setattr(sc, "eiscp_send", fake_send)
    monkeypatch.setattr(sc, "eiscp_query", fake_query)
    session._stream_loop = fake_stream_loop

    async def scenario():
        await session.start_session()
        after_start = list(calls)
        await session.stop_session()
        return after_start, list(calls)

    after_start, after_stop = asyncio.run(scenario())
    assert after_start == [("send", "PWR01"), ("query", "SLIQSTN"), ("send", "SLI2B")]
    assert after_stop[3:] == [("send", "SLI12"), ("send", "PWR00")]
    assert session.streaming is False


def test_session_start_is_idempotent(monkeypatch):
    """A second start while already streaming must not re-run the receiver prep."""
    session = sc.AirplaySession(_cfg())
    calls = []

    async def fake_send(cfg, cmd):
        calls.append(cmd)

    async def fake_query(cfg, cmd, expect, timeout=3.0):
        return "SLI12"

    async def fake_stream_loop():
        try:
            await asyncio.Event().wait()
        except asyncio.CancelledError:
            raise

    monkeypatch.setattr(sc, "eiscp_send", fake_send)
    monkeypatch.setattr(sc, "eiscp_query", fake_query)
    session._stream_loop = fake_stream_loop

    async def scenario():
        await session.start_session()
        await session.start_session()  # no-op
        n = len(calls)
        await session.stop_session()
        return n

    n_after_two_starts = asyncio.run(scenario())
    assert n_after_two_starts == 2  # PWR01 + SLI2B once, not twice


def test_start_session_restarts_a_stale_idle_session(monkeypatch):
    """Robustness (the session wedge, UTM 2026-06-09): a session that's been
    active but has streamed only SILENCE past the staleness window (the receiver
    may have dropped the idle RAOP stream) MUST be restarted on the next start —
    not no-op'd. Otherwise the next play's audio pours into a dead `stream_file`
    that never errors, and the room stays silent. The fix re-attaches a fresh
    AirPlay stream WITHOUT power-cycling the receiver.
    """
    import time

    session = sc.AirplaySession(_cfg())
    starts = 0

    async def fake_send(cfg, cmd):
        pass

    async def fake_query(cfg, cmd, expect, timeout=3.0):
        return "SLI12"

    async def fake_stream_loop():
        nonlocal starts
        starts += 1
        try:
            await asyncio.Event().wait()
        except asyncio.CancelledError:
            raise

    monkeypatch.setattr(sc, "eiscp_send", fake_send)
    monkeypatch.setattr(sc, "eiscp_query", fake_query)
    session._stream_loop = fake_stream_loop

    async def scenario():
        await session.start_session()  # 1st stream loop spins up
        await asyncio.sleep(0.01)
        # Simulate a long-idle session: no real audio for well past the window.
        session._last_audio_monotonic = None
        session._session_started_monotonic = time.monotonic() - 3600
        await session.start_session()  # stale → RESTART → 2nd stream loop
        await asyncio.sleep(0.01)
        n = starts
        await session.stop_session()
        return n

    assert asyncio.run(scenario()) == 2


def test_start_session_is_noop_when_audio_is_flowing(monkeypatch):
    """A second start on a HEALTHY session (real audio seen recently — e.g. a
    station change while already playing) must NOT restart the stream: the FIFO
    swaps content seamlessly on the same live AirPlay stream.
    """
    import time

    session = sc.AirplaySession(_cfg())
    starts = 0

    async def fake_send(cfg, cmd):
        pass

    async def fake_query(cfg, cmd, expect, timeout=3.0):
        return "SLI12"

    async def fake_stream_loop():
        nonlocal starts
        starts += 1
        try:
            await asyncio.Event().wait()
        except asyncio.CancelledError:
            raise

    monkeypatch.setattr(sc, "eiscp_send", fake_send)
    monkeypatch.setattr(sc, "eiscp_query", fake_query)
    session._stream_loop = fake_stream_loop

    async def scenario():
        await session.start_session()
        await asyncio.sleep(0.01)
        session._last_audio_monotonic = time.monotonic()  # audio is flowing now
        await session.start_session()  # healthy → no-op
        await asyncio.sleep(0.01)
        n = starts
        await session.stop_session()
        return n

    assert asyncio.run(scenario()) == 1


def test_fifo_reader_notes_real_audio_via_callback(tmp_path):
    """The reader feeds the session's liveness clock: every chunk of REAL audio
    (not an underrun silence tick) pings `on_audio`, so the session knows the
    stream is actually carrying content. Silence ticks must NOT ping it.
    """
    import os

    fifo = tmp_path / "living-room.pcm"
    os.mkfifo(fifo)
    cfg = dataclasses.replace(_cfg(), fifo_path=str(fifo))
    pings = []
    reader = sc._FifoWavReader(cfg, on_audio=lambda: pings.append(1))
    wfd = os.open(str(fifo), os.O_WRONLY | os.O_NONBLOCK)
    try:
        reader.read(len(sc._wav_header(cfg.sample_rate, cfg.channels)))  # header
        reader.read(65536)  # underrun → silence tick, NO ping
        assert pings == []
        os.write(wfd, b"\xab\xcd" * 100)
        reader.read(65536)  # real audio → ping
        assert pings == [1]
    finally:
        os.close(wfd)
        reader.close()


def test_start_session_reattaches_when_reader_latched_stale(monkeypatch):
    """Race-free path: the reader latches `_stale_latched` DURING the idle (well
    before the next play's audio), so even though that audio could ping the
    liveness clock, the latch still forces a re-attach on the next start."""
    session = sc.AirplaySession(_cfg())
    starts = 0

    async def fake_send(cfg, cmd):
        pass

    async def fake_query(cfg, cmd, expect, timeout=3.0):
        return "SLI12"

    async def fake_stream_loop():
        nonlocal starts
        starts += 1
        try:
            await asyncio.Event().wait()
        except asyncio.CancelledError:
            raise

    monkeypatch.setattr(sc, "eiscp_send", fake_send)
    monkeypatch.setattr(sc, "eiscp_query", fake_query)
    session._stream_loop = fake_stream_loop

    async def scenario():
        await session.start_session()
        await asyncio.sleep(0.01)
        # Reader latched stale during the idle, AND fresh audio has since pinged
        # the clock (the UDP race): the latch must still win.
        session._mark_stale()
        session._note_audio()
        await session.start_session()  # latched → RESTART
        await asyncio.sleep(0.01)
        n = starts
        await session.stop_session()
        return n

    assert asyncio.run(scenario()) == 2


def test_fifo_reader_latches_idle_after_sustained_silence(tmp_path):
    """The reader pings `on_idle` once the FIFO has been silent past the window
    (idle_secs=0 here → the first underrun tick latches), and never on real audio.
    """
    import os

    fifo = tmp_path / "living-room.pcm"
    os.mkfifo(fifo)
    cfg = dataclasses.replace(_cfg(), fifo_path=str(fifo))
    idles = []
    reader = sc._FifoWavReader(
        cfg, on_idle=lambda: idles.append(1), idle_secs=0.0
    )
    wfd = os.open(str(fifo), os.O_WRONLY | os.O_NONBLOCK)
    try:
        reader.read(len(sc._wav_header(cfg.sample_rate, cfg.channels)))  # header
        reader.read(65536)  # underrun, idle_secs=0 → latch
        assert idles == [1]
        os.write(wfd, b"\xab\xcd" * 100)
        reader.read(65536)  # real audio → no further idle ping this read
        assert idles == [1]
    finally:
        os.close(wfd)
        reader.close()


def test_fifo_reader_is_bufferediobase_and_prepends_wav_header(tmp_path):
    """Regression: the FIFO reader MUST be an io.BufferedIOBase so pyatv reads it
    synchronously (miniaudio decode thread). A plain object lands in pyatv's
    StreamReader path that awaits read() → 'A coroutine object is required' →
    'failed to init decoder', and nothing plays (UTM 2026-06-08). It must also
    emit the WAV header before the raw PCM so miniaudio can sniff the format.
    """
    src = tmp_path / "src.pcm"
    src.write_bytes(b"\x11\x22" * 1000)  # stand-in for the live FIFO PCM
    cfg = dataclasses.replace(_cfg(), fifo_path=str(src))
    reader = sc._FifoWavReader(cfg)
    try:
        assert isinstance(reader, io.BufferedIOBase)  # the load-bearing assertion
        assert reader.readable() and not reader.seekable()
        header = reader.read(44)  # canonical PCM WAV header length
        assert header[:4] == b"RIFF" and header[8:12] == b"WAVE"
        body = reader.read(2000)
        assert body[:4] == b"\x11\x22\x11\x22"
    finally:
        reader.close()


def test_fifo_reader_never_blocks_and_pads_underrun_with_silence(tmp_path):
    """Regression: read() MUST NOT block on an empty FIFO — it returns a bounded
    silence tick. The old *blocking* reader (open(..., buffering=0) + a blocking
    read) stalled miniaudio's decode thread on every gap, underran the Onkyo's
    AirPlay-2 real-time clock, and audio came out "very short" or silent — the
    real "no sound from the container" bug (UTM 2026-06-09). Real audio present
    is returned AS-IS, never diluted with silence padding.
    """
    import os
    import time

    fifo = tmp_path / "living-room.pcm"
    os.mkfifo(fifo)
    cfg = dataclasses.replace(_cfg(), fifo_path=str(fifo))
    reader = sc._FifoWavReader(cfg)  # opens the read end O_RDONLY|O_NONBLOCK
    wfd = os.open(str(fifo), os.O_WRONLY | os.O_NONBLOCK)  # writer attached, idle
    try:
        reader.read(len(sc._wav_header(cfg.sample_rate, cfg.channels)))  # drain header

        # Underrun: writer attached but nothing written → bounded silence, no block.
        t0 = time.monotonic()
        out = reader.read(65536)
        assert time.monotonic() - t0 < 1.0  # did NOT block on the empty pipe
        assert out == b"\x00" * sc._FifoWavReader.SILENCE_TICK  # bounded, not n=65536

        # Real audio present → returned exactly, NOT padded to the requested size.
        os.write(wfd, b"\xab\xcd" * 100)  # 200 bytes of "content"
        got = reader.read(65536)
        assert got == b"\xab\xcd" * 100  # as-is: 200 bytes, no silence dilution
    finally:
        os.close(wfd)
        reader.close()


def test_fresh_session_is_unreachable_with_no_cached_volume(monkeypatch):
    async def fake_reachable(cfg, timeout=2.0):
        return False  # no eISCP probe to a real receiver from the test env

    monkeypatch.setattr(sc, "eiscp_reachable", fake_reachable)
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
