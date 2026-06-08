"""Pure-helper tests for the airplay sidecar (eISCP framing + streaming WAV header).

The live AirPlay path needs pyatv + the real Onkyo (Pi-only, gate 1.6); these
tests lock down the deterministic byte-level helpers that the gate validated.
Skips cleanly where the sidecar's deps (pyatv/aiohttp) aren't installed.
"""
import struct

import pytest

sc = pytest.importorskip("airplay_sidecar")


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
    # fmt chunk: PCM(1), 2ch, 44100, 16-bit.
    fmt = struct.unpack("<IHHIIHH", hdr[16:40])
    assert fmt[1] == 1 and fmt[2] == 2 and fmt[3] == 44100 and fmt[6] == 16
