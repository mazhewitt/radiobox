#!/usr/bin/env python3
"""Throwaway probe: fire a LinkPlay EQ preset at the AudioPro A10 over TCP :8899.

Usage:
    python3 eq_probe.py [host] [index]

    host   LinkPlay device hostname/IP   (default: audio-pro.aduki.co.uk)
    index  EQ preset 0-4                  (default: 4 = Vocal/Spoken-Word)
           0=Flat/Normal  1=Classical  2=Pop  3=Jazz  4=Vocal

Goal: confirm MCU+EQS:n actually changes the AUX/line-in sound (the A10 plays
our audio via the 3.5mm cable, but this command travels over the network). Put
Radio 4 on, run with index 4 (Vocal) then index 3 (Jazz) and listen for a tone
change. If it moves, the content-aware EQ idea is viable.
"""
import socket
import struct
import sys

MAGIC = bytes([0x18, 0x96, 0x18, 0x20])
RESERVED = b"\x00" * 8


def linkplay_packet(payload: bytes) -> bytes:
    checksum = sum(payload) & 0xFFFFFFFF
    return (
        MAGIC
        + struct.pack("<I", len(payload))
        + struct.pack("<I", checksum)
        + RESERVED
        + payload
    )


def main() -> int:
    host = sys.argv[1] if len(sys.argv) > 1 else "audio-pro.aduki.co.uk"
    index = sys.argv[2] if len(sys.argv) > 2 else "4"
    payload = f"MCU+EQS:{index}".encode("ascii")
    pkt = linkplay_packet(payload)
    try:
        with socket.create_connection((host, 8899), timeout=3) as s:
            s.sendall(pkt)
        print(f"sent {payload.decode()} -> {host}:8899  ({len(pkt)} bytes)")
        return 0
    except OSError as e:
        print(f"failed to reach {host}:8899 -> {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
