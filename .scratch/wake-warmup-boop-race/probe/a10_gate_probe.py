#!/usr/bin/env python3
"""A10 line-in gate probe: how long does the real warm-up poke take to open
the A10's signal-sense gate after a LONG idle?

Run on the Pi host as root every 5 minutes (transient systemd timer, see
README in this directory). Each tick:

  1. Polls the A10 once. `status != "stop"` -> the amp is (or just was)
     passing audio: stamp `last_active` and exit. Unreachable -> exit.
  2. If the box has been idle (no A10 activity seen, no wake detected) for
     >= MIN_IDLE_S and no probe ran in the last COOLDOWN_S, plays the exact
     poke the satellite plays at wake (`pw-play --media-role=Notification
     warmup.wav` inside the wakeword container) while polling the A10's
     getPlayerStatus as fast as it answers, for SAMPLE_S seconds.
  3. Five minutes later runs the same probe as a CONTROL (gate minutes-cold,
     the condition July's 1.18 s figure was measured in).

One JSON line per probe -> RESULTS (survives reboot). Idle granularity is the
tick interval (5 min). The -42 dBFS poke is the same asset every wake plays
and was user-confirmed inaudible (2026-07-11).
"""
from __future__ import annotations

import json
import os
import ssl
import subprocess
import sys
import time
import urllib.request

A10_URL = "https://192.168.2.182/httpapi.asp?command=getPlayerStatus"
STATE_DIR = os.environ.get("PROBE_STATE_DIR", "/var/lib/a10-gate-probe")
RESULTS = os.path.join(STATE_DIR, "results.ndjson")
MIN_IDLE_S = int(os.environ.get("MIN_IDLE_S", 3 * 3600))
COOLDOWN_S = int(os.environ.get("COOLDOWN_S", 6 * 3600))
CONTROL_DELAY_S = int(os.environ.get("CONTROL_DELAY_S", 300))
SAMPLE_S = float(os.environ.get("SAMPLE_S", 15))
POKE = ["podman", "exec", "radiobox-wakeword",
        "pw-play", "--media-role=Notification", "/opt/radiobox/canned/warmup.wav"]

_CTX = ssl._create_unverified_context()  # A10 serves a self-signed cert


def a10_status() -> str:
    try:
        with urllib.request.urlopen(A10_URL, timeout=1.0, context=_CTX) as r:
            return json.loads(r.read().decode("utf-8", "replace")).get("status", "?")
    except Exception:
        return "unreachable"


def _read_int(name: str) -> int:
    try:
        with open(os.path.join(STATE_DIR, name)) as f:
            return int(f.read().strip() or 0)
    except (OSError, ValueError):
        return 0


def _write_int(name: str, value: int) -> None:
    with open(os.path.join(STATE_DIR, name), "w") as f:
        f.write(str(value))


def last_wake_epoch() -> int:
    out = subprocess.run(
        ["journalctl", "-u", "radiobox-wakeword", "--since", "-12h",
         "-o", "short-unix", "--no-pager", "-g", "wake detected"],
        capture_output=True, text=True,
    ).stdout.strip().splitlines()
    for line in reversed(out):
        try:
            return int(float(line.split()[0]))
        except (ValueError, IndexError):
            continue
    return 0


def probe(kind: str, idle_s: int) -> dict:
    t0 = time.monotonic()
    proc = subprocess.Popen(POKE, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    samples: list[tuple[int, str]] = []
    first_play_ms = None
    while time.monotonic() - t0 < SAMPLE_S:
        s = a10_status()
        t = int((time.monotonic() - t0) * 1000)
        samples.append((t, s))
        if first_play_ms is None and s == "play":
            first_play_ms = t
        time.sleep(0.1)
    try:
        _, err = proc.communicate(timeout=10)
    except subprocess.TimeoutExpired:
        proc.kill()
        _, err = proc.communicate()
    return {
        "ts": int(time.time()),
        "kind": kind,
        "idle_s": idle_s,
        "first_play_ms": first_play_ms,
        "pwplay_rc": proc.returncode,
        "pwplay_stderr": (err or b"").decode("utf-8", "replace")[-400:],
        "n_samples": len(samples),
        "samples": samples,
    }


def record(result: dict) -> None:
    with open(RESULTS, "a") as f:
        f.write(json.dumps(result) + "\n")


def main() -> int:
    os.makedirs(STATE_DIR, exist_ok=True)
    now = int(time.time())
    status = a10_status()
    if status == "unreachable":
        return 0
    if status != "stop":
        _write_int("last_active", now)
        return 0
    last_active = _read_int("last_active")
    if last_active == 0:  # first tick after install: idle unknown, start the clock
        _write_int("last_active", now)
        return 0
    idle_s = now - max(last_active, last_wake_epoch())
    if idle_s < MIN_IDLE_S or now - _read_int("last_probe") < COOLDOWN_S:
        return 0

    _write_int("last_probe", now)
    record(probe("cold", idle_s))
    _write_int("last_active", int(time.time()))

    time.sleep(CONTROL_DELAY_S)
    if a10_status() != "stop" or last_wake_epoch() > now:
        return 0  # someone used it in between: the control would not be clean
    record(probe("control", int(time.time()) - _read_int("last_active")))
    _write_int("last_active", int(time.time()))
    return 0


if __name__ == "__main__":
    sys.exit(main())
