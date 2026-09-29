"""eISCP framing/parsing and the shared power-on + AirPlay-select sequence."""
import asyncio
import struct

import pytest

import eiscp  # plain import: a broken move must FAIL, not skip


def _frame(payload: bytes, data_size=None) -> bytes:
    size = len(payload) if data_size is None else data_size
    return b"ISCP" + struct.pack(">II", 16, size) + bytes([0x01, 0, 0, 0]) + payload


@pytest.mark.parametrize(
    "data, expected",
    [
        (_frame(b"!1SLI12\x1a\r\n"), "SLI12"),  # EOF + CRLF trailer stripped
        (_frame(b"!1PWR01\r\n"), "PWR01"),  # no EOF byte
        (_frame(b"!1PWR00\x1a"), "PWR00"),
        (_frame(b"SLI2B\r\n"), "SLI2B"),  # no "!1" unit prefix: returned as-is
        (_frame(b"!1SLI12\x1a\r\nGARBAGE"), "SLI12"),  # past the EOF is ignored
        # data_size bounds the payload: bytes past it (no EOF byte to stop at)
        # must not leak into the command body.
        (_frame(b"!1PWR01XYZ", data_size=7), "PWR01"),
        # a second frame's payload following this one (no EOF trailer) is excluded
        (_frame(b"!1PWR01\r\n") + b"!1PWR00\r\n", "PWR01"),
        (b"ISCP" + b"\x00" * 11, None),  # shorter than a header
        (b"XXXX" + _frame(b"!1PWR01\r\n")[4:], None),  # bad magic
        (b"", None),
    ],
)
def test_parse_eiscp_payload(data, expected):
    assert eiscp._parse_eiscp_payload(data) == expected


def test_parse_round_trips_the_packet_builder():
    assert eiscp._parse_eiscp_payload(eiscp._eiscp_packet("SLIQSTN")) == "SLIQSTN"


def test_power_on_and_select_airplay_orders_pwr_remember_then_select():
    calls = []

    async def send(cfg, cmd):
        calls.append(cmd)

    async def remember():
        calls.append("<remember>")

    class Cfg:
        airplay_input = "2B"

    asyncio.run(eiscp.power_on_and_select_airplay(Cfg(), send=send, remember=remember))
    assert calls == ["PWR01", "<remember>", "SLI2B"]


def test_power_on_and_select_airplay_without_remember_is_the_bare_pair():
    calls = []

    async def send(cfg, cmd):
        calls.append(cmd)

    class Cfg:
        airplay_input = "2B"

    asyncio.run(eiscp.power_on_and_select_airplay(Cfg(), send=send))
    assert calls == ["PWR01", "SLI2B"]
