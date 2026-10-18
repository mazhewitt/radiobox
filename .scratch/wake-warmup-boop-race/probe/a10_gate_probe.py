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
  4. (2026-10-18) Five minutes after that, a RESUME arm: no audio, just the
     A10 API `setPlayerCmd:resume` (only in line-in mode 60, status stop), the
     candidate fix that opened the gate 3/3 by ear during a deaf spell. The
     -42 arms before it say whether this tick fell in a deaf spell.

One JSON line per probe -> RESULTS (survives reboot). Idle granularity is the
tick interval (5 min). The -42 dBFS poke is the same asset every wake plays
and was user-confirmed inaudible (2026-07-11); the resume arm plays nothing.
"""
from __future__ import annotations

import json
import os
import ssl
import subprocess
import sys
import time
import urllib.request

A10_API = "https://192.168.2.182/httpapi.asp?command="
A10_URL = A10_API + "getPlayerStatus"
LINE_IN_MODE = "60"  # the A10's getPlayerStatus mode while on line-in (undocumented)
STATE_DIR = os.environ.get("PROBE_STATE_DIR", "/var/lib/a10-gate-probe")
RESULTS = os.path.join(STATE_DIR, "results.ndjson")
MIN_IDLE_S = int(os.environ.get("MIN_IDLE_S", 3 * 3600))
COOLDOWN_S = int(os.environ.get("COOLDOWN_S", 6 * 3600))
CONTROL_DELAY_S = int(os.environ.get("CONTROL_DELAY_S", 300))
RESUME_DELAY_S = int(os.environ.get("RESUME_DELAY_S", 300))
SAMPLE_S = float(os.environ.get("SAMPLE_S", 15))
POKE = ["podman", "exec", "radiobox-wakeword",
        "pw-play", "--media-role=Notification", "/opt/radiobox/canned/warmup.wav"]

_CTX = ssl._create_unverified_context()  # A10 serves a self-signed cert


def a10_state() -> tuple[str, str]:
    """(status, mode); ("unreachable", "?") when the A10 doesn't answer."""
    try:
        with urllib.request.urlopen(A10_URL, timeout=1.0, context=_CTX) as r:
            d = json.loads(r.read().decode("utf-8", "replace"))
            return d.get("status", "?"), d.get("mode", "?")
    except Exception:
        return "unreachable", "?"


def a10_status() -> str:
    return a10_state()[0]


def a10_command(command: str) -> str:
    try:
        with urllib.request.urlopen(A10_API + command, timeout=3.0, context=_CTX) as r:
            return r.read().decode("utf-8", "replace")[:200]
    except Exception as e:
        return f"error: {e}"[:200]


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


def probe(kind: str, idle_s: int, resume: bool = False) -> dict:
    """Poke arm (play warmup.wav) or, with `resume`, the silent API arm."""
    t0 = time.monotonic()
    proc = None
    api_resp = None
    if resume:
        api_resp = a10_command("setPlayerCmd:resume")
    else:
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
    err = b""
    if proc is not None:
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
        "api_resp": api_resp,
        "pwplay_rc": proc.returncode if proc is not None else None,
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

    time.sleep(RESUME_DELAY_S)
    status, mode = a10_state()
    if status != "stop" or mode != LINE_IN_MODE or last_wake_epoch() > now:
        return 0  # gate still open, A10 off line-in, or someone used it
    record(probe("resume", int(time.time()) - _read_int("last_active"), resume=True))
    _write_int("last_active", int(time.time()))
    return 0


if __name__ == "__main__":
    sys.exit(main())
