#!/usr/bin/env python3
"""LinkPlay HTTP-API probe/diagnostic for the AudioPro A10 (httpapi.asp).

Unlike the raw :8899 MCU socket, the HTTP API replies — so we can read EQ state
back and PROVE whether a command landed, instead of firing blind.

Usage:
    python3 eq_http_probe.py                 # dump device info + EQ state/list
    python3 eq_http_probe.py on              # turn EQ on
    python3 eq_http_probe.py off             # turn EQ off
    python3 eq_http_probe.py load <Name>     # load a named preset (from the list)
    python3 eq_http_probe.py raw <command>   # send any httpapi.asp command verbatim

Host defaults to audio-pro.aduki.co.uk; override with HOST=... env var.
Tries http first, then https (LinkPlay firmwares vary; https is self-signed).
"""
import os
import ssl
import sys
import urllib.parse
import urllib.request

HOST = os.environ.get("HOST", "audio-pro.aduki.co.uk")
_SSL = ssl.create_default_context()
_SSL.check_hostname = False
_SSL.verify_mode = ssl.CERT_NONE


def call(command: str) -> str:
    last = None
    # Preserve ':' (the cmd/arg separator) but encode spaces etc. in names.
    enc = urllib.parse.quote(command, safe=":")
    for scheme in ("http", "https"):
        url = f"{scheme}://{HOST}/httpapi.asp?command={enc}"
        try:
            ctx = _SSL if scheme == "https" else None
            with urllib.request.urlopen(url, timeout=4, context=ctx) as r:
                return r.read().decode("utf-8", "replace").strip()
        except Exception as e:  # noqa: BLE001 - diagnostic, surface everything
            last = f"{scheme}: {e}"
    return f"<error: {last}>"


def dump() -> None:
    for cmd in (
        "getStatusEx",      # device identity + firmware
        "getPlayerStatus",  # what's playing / source
        "EQGetStat",        # is EQ on or off?
        "EQGetList",        # which preset names exist on this firmware
        "EQGetLevel",       # current preset / levels (firmware-dependent)
        "getEQ",            # older firmwares
    ):
        print(f"\n### {cmd}\n{call(cmd)}")


def main() -> int:
    args = sys.argv[1:]
    if not args:
        print(f"# host: {HOST}")
        dump()
        return 0
    verb = args[0].lower()
    if verb == "on":
        print(call("EQOn"))
    elif verb == "off":
        print(call("EQOff"))
    elif verb == "load" and len(args) > 1:
        print(call(f"EQLoad:{args[1]}"))
    elif verb == "raw" and len(args) > 1:
        print(call(args[1]))
    else:
        print(__doc__)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
