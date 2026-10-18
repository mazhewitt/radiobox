#!/usr/bin/env python3
"""One A10 gate trial, run on the Pi as root (ssh radiobox-pi 'sudo python3 - ARGS' < a10_trial.py).

Optionally sends an A10 API command and/or plays a poke asset, polls
getPlayerStatus for --sample seconds (printing transitions), then plays
--boops boops (0.4 s each, ~2 s apart) as an ear test of the gate.
Stamps the gate probe's last_active so its timer stays out of the way.
"""
import argparse
import json
import os
import ssl
import subprocess
import sys
import time
import urllib.request

A10 = "https://192.168.2.182/httpapi.asp?command="
CTX = ssl._create_unverified_context()
CANNED = "/opt/radiobox/canned/"


def api(cmd, timeout=2.0):
    try:
        with urllib.request.urlopen(A10 + cmd, timeout=timeout, context=CTX) as r:
            return r.read().decode("utf-8", "replace")
    except Exception as e:
        return f"ERR {e}"


def status():
    raw = api("getPlayerStatus", 1.0)
    try:
        d = json.loads(raw)
        return d.get("status", "?"), d.get("mode", "?")
    except Exception:
        return "unreachable", "?"


def play(asset):
    return subprocess.Popen(
        ["podman", "exec", "radiobox-wakeword", "pw-play", "--media-role=Notification", CANNED + asset],
        stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)


def stamp_probe():
    try:
        with open("/var/lib/a10-gate-probe/last_active", "w") as f:
            f.write(str(int(time.time())))
    except OSError:
        pass


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--api")
    ap.add_argument("--poke")
    ap.add_argument("--sample", type=float, default=15)
    ap.add_argument("--boops", type=int, default=2)
    ap.add_argument("--force", action="store_true")
    ap.add_argument("--boop-at", default="", help="comma-separated ms offsets after t0")
    a = ap.parse_args()
    stamp_probe()
    s, m = status()
    print(f"baseline status={s} mode={m}")
    if s != "stop" and not a.force:
        print("NOT stop -> gate already open (or A10 unreachable); aborting")
        return 2
    t0 = time.monotonic()
    ms = lambda: int((time.monotonic() - t0) * 1000)
    boop_at = [int(x) for x in a.boop_at.split(",") if x]

    def boop_thread():
        for off in boop_at:
            delay = off / 1000 - (time.monotonic() - t0)
            if delay > 0:
                time.sleep(delay)
            print(f"{ms():6d} ms boop (scheduled {off})", flush=True)
            play("boop.wav").wait()

    import threading
    threading.Thread(target=boop_thread, daemon=True).start()
    proc = play(a.poke) if a.poke else None
    if a.poke:
        print(f"{ms():6d} ms poke started {a.poke}")
    if a.api:
        resp = api(a.api, 3.0)
        print(f"{ms():6d} ms api {a.api} -> {resp[:200]!r}")
    last = None
    first_play = None
    while time.monotonic() - t0 < a.sample:
        cur = status()
        if cur != last:
            print(f"{ms():6d} ms status={cur[0]} mode={cur[1]}")
            last = cur
        if first_play is None and cur[0] == "play":
            first_play = ms()
        time.sleep(0.1)
    if proc:
        try:
            _, err = proc.communicate(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            _, err = proc.communicate()
        print(f"poke rc={proc.returncode} stderr={err.decode()[-200:]!r}")
    print(f"first_play_ms={first_play}")
    for i in range(a.boops):
        print(f"{ms():6d} ms boop {i + 1}")
        play("boop.wav").wait()
        time.sleep(1.6)
    s, m = status()
    print(f"{ms():6d} ms end status={s} mode={m}")
    stamp_probe()
    return 0


if __name__ == "__main__":
    sys.exit(main())
